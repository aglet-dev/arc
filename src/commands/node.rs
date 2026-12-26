//! `arc node add`, `rm`, `ls` and `refresh`

use std::path::Path;
use std::thread;
use std::time::Duration;

use arc::client::{Connection, Failure, How, open_installed};
use arc::config::{Node, Nodes};
use arc::deploy;
use arc::files;
use arc::model::{Error, ErrorCode, VERSION, exit, printable, printable_name};
use arc::request::{Leave, Looked, Machine, Refresh, Reply, Request};
use arc::transport::{Reuse, Ssh};
use ash::text::command_line;
use serde::Serialize;

use super::{Context, Response, at, find};
use crate::cli::{NodeAddArgs, NodeCommand, NodeRefreshArgs, NodeRmArgs};

/// What `logind` may take to end the processes of a login that is over.
const AFTERMATH: Duration = Duration::from_millis(1500);
/// How many variables of a node `arc node ls` names.
const MAX_NAMED: usize = 10;

pub fn node(context: &Context, command: NodeCommand) -> Result<Response, Error> {
    match command {
        NodeCommand::Add(args) => add(context, args),
        NodeCommand::Rm(args) => rm(context, args),
        NodeCommand::Ls => ls(context),
        NodeCommand::Refresh(args) => refresh(context, args),
    }
}

/// A node as `--json` shows it.
#[derive(Serialize)]
struct NodeData {
    name: String,
    ssh: String,
    platform: &'static str,
    tags: Vec<String>,
    workdir: String,
    /// Names only, as everywhere.
    env: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rtt_ms: Option<u64>,
}

impl NodeData {
    fn new(name: &str, node: &Node) -> Self {
        Self {
            name: name.to_owned(),
            ssh: node.ssh.clone(),
            platform: node.platform.target(),
            tags: node.all_tags(),
            workdir: node.workdir().to_owned(),
            env: node.env.keys().cloned().collect(),
            rtt_ms: None,
        }
    }
}

// ----- arc node add -----

fn add(context: &Context, args: NodeAddArgs) -> Result<Response, Error> {
    let name = args.name;
    let known = Nodes::load()?;
    let is_taken = |nodes: &Nodes| nodes.nodes.contains_key(&name) && !args.force;
    let taken = || {
        let message = format!("there is a node '{name}' already; to replace it, add --force");
        Error::new(ErrorCode::Node, message)
    };
    if is_taken(&known) {
        return Err(taken());
    }
    let ssh = Ssh::new(&args.ssh)?;
    let platform = deploy::detect(&ssh)?;
    let mut connection = install_if_missing(context, &name, &ssh, args.runner_binary.as_deref())?;
    let rtt = connection.ping()?;
    let mut machine = ask_machine(&mut connection, args.workdir.as_deref())?;
    drop(connection);
    if let Some(workdir) = &args.workdir
        && !machine.has_workdir
    {
        if let Some(local) = local_home(workdir) {
            let message = format!(
                "no such directory on {name}: {workdir}\nyour shell has put the home directory of \
                 this machine there; to use that of {name}: --workdir {}",
                command_line(&[format!("~/{local}")]),
            );
            return Err(Error::new(ErrorCode::Directory, message));
        }
        context.note(&format!(
            "{} does not exist on {name} yet",
            printable_name(&machine.workdir)
        ));
    }
    if let Some(problem) = machine.problem.take() {
        context.note(&printable(&problem));
    }
    check_survival(&ssh)?;
    let node = Node {
        ssh: args.ssh,
        workdir: args.workdir,
        platform,
        tags: args.tags,
        env: args.env.into_iter().collect(),
    };
    Nodes::update(|nodes| match is_taken(nodes) {
        true => Err(taken()),
        false => Ok(nodes.nodes.insert(name.clone(), node.clone())),
    })?;
    let mut data = NodeData::new(&name, &node);
    data.workdir = printable_name(&machine.workdir);
    data.rtt_ms = Some(rtt.as_millis() as u64);
    let text = format!(
        "[arc] added {name}: {}, {}ms, workdir {}, tags {}\n",
        data.platform,
        rtt.as_millis(),
        data.workdir,
        data.tags.join(",")
    );
    Ok(context.respond("node", data, text))
}

fn install_if_missing(
    context: &Context,
    name: &str,
    ssh: &Ssh,
    given: Option<&Path>,
) -> Result<Connection, Error> {
    let how = How::default();
    if given.is_none() {
        match Connection::open(ssh, how) {
            Ok(connection) => return Ok(connection),
            Err(Failure::Error(error)) => return Err(error),
            Err(Failure::NotInstalled { .. }) => {}
        }
    }
    deploy::install(ssh, deploy::detect(ssh)?, given)?;
    context.note(&format!("installed runner {VERSION} on {name}"));
    open_installed(ssh, how)
}

fn ask_machine(connection: &mut Connection, workdir: Option<&str>) -> Result<Machine, Error> {
    let workdir = workdir.unwrap_or("~").to_owned();
    match connection.ask(&Request::Refresh(Refresh { workdir }))? {
        Reply::Machine(machine) => Ok(machine),
        _ => Err(unexpected()),
    }
}

fn unexpected() -> Error {
    Error::new(ErrorCode::Protocol, "the runner has given another answer")
}

/// The rest of a path below the home directory of this machine.
pub fn local_home(path: &str) -> Option<String> {
    let home = files::home().ok()?;
    let rest = Path::new(path).strip_prefix(&home).ok()?;
    (home != Path::new("/")).then(|| rest.to_string_lossy().into_owned())
}

/// Leaves a process behind, disconnects, and looks for it in a new connection.
fn check_survival(ssh: &Ssh) -> Result<(), Error> {
    let how = How {
        reuse: Reuse::Fresh,
        ..How::default()
    };
    let ask = |request: &Request| open_installed(ssh, how)?.ask(request);
    let survives = |is_scoped: bool| -> Result<Looked, Error> {
        let Reply::Left { process } = ask(&Request::Leave(Leave { is_scoped }))? else {
            return Err(unexpected());
        };
        thread::sleep(AFTERMATH);
        match ask(&Request::Look { process })? {
            Reply::Looked(looked) => Ok(looked),
            _ => Err(unexpected()),
        }
    };
    let plain = survives(false)?;
    if plain.is_alive {
        ask(&Request::UseScope { on: false })?;
        return Ok(());
    }
    let user = printable_name(&plain.user);
    let refused = |problem: &str, remedy: &str| {
        let message = format!(
            "this machine ends every process of a user who logs out, so no job would outlive its \
             connection\n{problem}\n{remedy}"
        );
        Err(Error::new(ErrorCode::Survival, message))
    };
    let by_admin = "an administrator can change that with KillUserProcesses=no in \
                    /etc/systemd/logind.conf";
    let linger = format!("run this there, and then add the node again: loginctl enable-linger {user}");
    match survives(true) {
        // Without a login, the user manager itself ends after some seconds.
        Ok(looked) if looked.is_alive && looked.lingers != Some(true) => refused(
            "a scope of the user manager of systemd would do, but that ends with the last login",
            &linger,
        ),
        Ok(looked) if looked.is_alive => {
            ask(&Request::UseScope { on: true })?;
            Ok(())
        }
        Ok(looked) if looked.lingers == Some(false) => {
            refused("a scope of systemd does not change that", &linger)
        }
        Ok(_) => refused("a scope of systemd does not change that", by_admin),
        Err(error) if error.code == ErrorCode::Survival => {
            refused(&printable(&error.message), &format!("{linger}\nor {by_admin}"))
        }
        Err(error) => Err(error),
    }
}

// ----- arc node refresh -----

#[derive(Serialize)]
struct RefreshData {
    name: String,
    variables: Vec<String>,
    problem: Option<String>,
}

fn refresh(context: &Context, args: NodeRefreshArgs) -> Result<Response, Error> {
    let name = &args.name;
    let node = find(name)?;
    let ssh = node.ssh()?;
    let connection = install_if_missing(context, name, &ssh, args.runner_binary.as_deref());
    let mut connection = connection.map_err(at(name))?;
    let machine = ask_machine(&mut connection, node.workdir.as_deref()).map_err(at(name))?;
    let problem = machine.problem.map(|problem| printable(&problem));
    let text = match &problem {
        None => format!(
            "[arc] {name}: read {} variables of the login shell\n",
            machine.variables.len()
        ),
        Some(problem) => format!("[arc] {name}: {problem}\n"),
    };
    let is_ok = problem.is_none();
    let data = RefreshData {
        name: name.clone(),
        variables: machine
            .variables
            .iter()
            .map(|name| printable_name(name))
            .collect(),
        problem,
    };
    let response = context.respond("node", data, text);
    Ok(Response {
        exit: if is_ok { 0 } else { exit::FAILURE },
        ..response
    })
}

// ----- arc node ls -----

fn ls(context: &Context) -> Result<Response, Error> {
    let nodes = Nodes::load()?;
    let data: Vec<NodeData> = nodes
        .nodes
        .iter()
        .map(|(name, node)| NodeData::new(name, node))
        .collect();
    let line = |node: &NodeData| {
        let env = match node.env.len() {
            0 => String::new(),
            count => {
                let names = node.env[..count.min(MAX_NAMED)].join(",");
                let more = if count > MAX_NAMED { ",..." } else { "" };
                format!(" env {names}{more}")
            }
        };
        format!(
            "[{}] {} {} workdir {}{env}\n",
            node.name,
            node.ssh,
            node.tags.join(","),
            node.workdir
        )
    };
    let text = match data.is_empty() {
        true => "[arc] no nodes yet; to add one: arc node add NAME USER@HOST\n".to_owned(),
        false => data.iter().map(line).collect(),
    };
    #[derive(Serialize)]
    struct Data {
        nodes: Vec<NodeData>,
    }
    Ok(context.respond("node", Data { nodes: data }, text))
}

// ----- arc node rm -----

fn rm(context: &Context, args: NodeRmArgs) -> Result<Response, Error> {
    let name = &args.name;
    find(name)?;
    Nodes::update(|nodes| Ok(nodes.nodes.remove(name)))?;
    #[derive(Serialize)]
    struct Data<'a> {
        name: &'a str,
    }
    let text = format!("[arc] forgot {name}; what is installed there stays\n");
    Ok(context.respond("node", Data { name }, text))
}

