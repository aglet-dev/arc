//! `arc run`, `start`, `wait`, `log`, `stop` and `status`

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use arc::client::{Errand, How, Outcome, Peer, connect};
use arc::config::{Node, Nodes};
use arc::files;
use arc::model::{Envelope, Error, ErrorCode, exit, printable};
use arc::names::{JobName, LogName};
use arc::proto::{Frame, Lost};
use arc::request::{self, Answer, Form, Job, Ready, Reply, Request};
use arc::script::MAX_SIZE;
use ash::cmdline::Script;
use ash::process::{STOP_SIGNALS, on_first_signal, watch_signals};
use ash::text::{Text, command_line};
use serde_json::{Value, json};

use super::node::local_home;
use super::{Context, Response, at, find};
use crate::cli::{
    LogArgs, PlaceArgs, RunArgs, StartArgs, StatusArgs, StopArgs, WaitArgs, parse_job,
};

const DEFAULT_DETACH_AFTER: Duration = Duration::from_secs(15);
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Below the 120 seconds after which some hosts stop a command.
const DEFAULT_WAIT: Duration = Duration::from_secs(110);
/// A command that cannot work often ends at once, so it is worth to look so long.
const GLANCE: Duration = Duration::from_millis(300);
const DEFAULT_GRACE: Duration = Duration::from_secs(5);
/// As for `ash start`.
const DEFAULT_READY_WAIT: Duration = Duration::from_secs(30);
/// For each node of `arc status`.
const PROBE: Duration = Duration::from_secs(5);

// ----- arc run -----

pub fn run(context: &Context, args: RunArgs, has_dashes: bool) -> Result<Response, Error> {
    let Some(name) = args.node else {
        return Err(which_node()?);
    };
    let timeout = args.timeout.unwrap_or(DEFAULT_TIMEOUT);
    let wait = args.detach_after.unwrap_or(DEFAULT_DETACH_AFTER);
    let job = NewJob {
        node: name,
        name: None,
        env_files: env_files(&args.place)?,
        ready: None,
        dir: args.place.dir.clone(),
        form: form(args.command, args.place, has_dashes, "arc run -n NODE")?,
        time_limit: Some(timeout).filter(|limit| !limit.is_zero()),
        wait,
    };
    launch(context, "run", job, args.raw)
}

/// Asks to name a node, although there may be only one.
fn which_node() -> Result<Error, Error> {
    let nodes = Nodes::load()?;
    let names: Vec<&str> = nodes.nodes.keys().map(String::as_str).collect();
    Ok(Error::usage(match names.is_empty() {
        true => "there are no nodes yet; to add one: arc node add NAME USER@HOST".to_owned(),
        false => format!("name the node with -n; there is {}", names.join(", ")),
    }))
}

struct NewJob {
    node: String,
    name: Option<String>,
    dir: Option<OsString>,
    form: Form,
    env_files: Vec<String>,
    ready: Option<Ready>,
    time_limit: Option<Duration>,
    wait: Duration,
}

fn env_files(place: &PlaceArgs) -> Result<Vec<String>, Error> {
    let text = |path: &OsString| path.to_str().map(str::to_owned);
    let paths = place.env_files.iter().map(text);
    let paths: Option<Vec<String>> = paths.collect();
    paths.ok_or_else(|| Error::usage("a path of --env-file is not valid Unicode"))
}

/// Finds out in which way the command was written, and whether `ash` takes it.
fn form(
    command: Vec<OsString>,
    place: PlaceArgs,
    has_dashes: bool,
    call: &str,
) -> Result<Form, Error> {
    let text = |given: OsString| {
        let text = given.into_string();
        text.map_err(|_| Error::usage("the command is not valid Unicode"))
    };
    if let Some(shell) = place.shell {
        return Ok(Form::Shell(text(shell)?));
    }
    let words: Vec<Text> = command.into_iter().map(Text).collect();
    if let Some(path) = place.script {
        return Ok(Form::Script(read_script(&path, words)?));
    }
    if let [line] = &words[..]
        && !has_dashes
    {
        let line = text(line.0.clone())?;
        // The other side does the same, but this tells it at once.
        if let Err(problem) = Script::parse(&line) {
            let use_shell = command_line(&["--shell", &line]);
            let message = format!(
                "{}\nto let the shell of the node run it: {call} {use_shell}",
                problem.to_string().replace("ash", "arc")
            );
            return Err(Error::new(ErrorCode::UnsupportedSyntax, message));
        }
        return Ok(Form::Line(line));
    }
    match Script::from_argv(&words) {
        Some(_) => Ok(Form::Program(words)),
        None => Err(Error::usage(format!(
            "there is no command to run\nuse: {call} -- PROGRAM [ARGUMENT]..."
        ))),
    }
}

fn read_script(path: &Path, args: Vec<Text>) -> Result<arc::script::Script, Error> {
    let is_input = path == Path::new("-");
    let read = match is_input {
        true => {
            let mut content = Vec::new();
            // More than that is refused, so nobody has to wait for it.
            let mut input = io::stdin().lock().take(MAX_SIZE as u64 + 1);
            input.read_to_end(&mut content).map(|_| content)
        }
        false => fs::read(path),
    };
    let content = read.map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => {
            let message = format!("no such file here: {}", path.display());
            Error::new(ErrorCode::NotFound, message)
        }
        _ => files::cannot_use(path, &error),
    })?;
    let name = path.file_name().filter(|_| !is_input);
    arc::script::Script::new(name, content, args)
}

/// What a signal has to say about the job of this call.
#[derive(Default)]
struct Progress {
    run: Option<u64>,
}

fn launch(
    context: &Context,
    command: &'static str,
    job: NewJob,
    is_raw: bool,
) -> Result<Response, Error> {
    let name = job.node.clone();
    let node = find(&name)?;
    let dir = job.dir.map(|dir| dir.into_string()).transpose();
    let dir = dir.map_err(|_| Error::usage("the directory is not valid Unicode"))?;
    let request = request::Run {
        context: context.request(&name, &node)?,
        request: files::random(),
        name: job.name,
        dir: dir.clone(),
        form: job.form,
        env: node.env.clone(),
        env_files: job.env_files,
        ready: job.ready,
        time_limit_ms: job.time_limit.map(|limit| limit.as_millis() as u64),
        wait_ms: 0,
    };
    let id = request.request.clone();
    let attended = attend(
        context,
        (&name, &node),
        Job::Request(id.clone()),
        true,
        &|passed| {
            // Also if the connection took longer than all of it.
            let wait = job.wait.saturating_sub(passed).max(GLANCE.min(job.wait));
            Request::Run(request::Run {
                wait_ms: wait.as_millis() as u64,
                ..request.clone()
            })
        },
    );
    let attended = attended.map_err(|error| hint_at_home(&name, dir.as_deref(), error));
    match attended {
        Err(error) if error.code == ErrorCode::Unreachable && context.is_json => {
            Ok(unreachable(command, &name, error))
        }
        Err(error) => Err(at(&name)(error)),
        Ok(attended) => show(context, command, vec![attended], is_raw),
    }
}

/// The local shell may have put the home directory of this machine into a path.
fn hint_at_home(name: &str, dir: Option<&str>, error: Error) -> Error {
    let local = dir.and_then(local_home);
    match (error.code, local) {
        (ErrorCode::Directory, Some(rest)) => {
            let dir = command_line(&[format!("~/{rest}")]);
            let message = format!(
                "{error}\nyour shell has put the home directory of this machine there; to use that \
                 of {name}: -C {dir}"
            );
            Error::new(error.code, message)
        }
        _ => error,
    }
}

fn unreachable(command: &'static str, name: &str, error: Error) -> Response {
    let result = json!({
        "node": name,
        "status": "unreachable",
        "exit_code": null,
        "notes": [error.message],
    });
    let data = json!({ "exit_code": exit::FAILURE, "results": [result] });
    let mut envelope = Envelope::new(command, false, data);
    envelope.error = Some(at(name)(error));
    Response::json(&envelope, exit::FAILURE)
}

/// What has come of one job.
struct Attended {
    node: String,
    /// The number if it is known, and otherwise the request.
    job: Job,
    outcome: Outcome,
}

/// Starts a job or waits for one, and goes on with it in a new connection if the
/// first one is lost. A signal ends this process, but never the job.
fn attend(
    context: &Context,
    (name, node): (&str, &Node),
    job: Job,
    starts_jobs: bool,
    request: &dyn Fn(Duration) -> Request,
) -> Result<Attended, Error> {
    let progress = Arc::new(Mutex::new(Progress::default()));
    let lock = |progress: &Mutex<Progress>| {
        let progress = progress.lock().unwrap_or_else(PoisonError::into_inner);
        progress.run
    };
    if starts_jobs {
        let signals = watch_signals(&STOP_SIGNALS, true)
            .map_err(|error| Error::io(format!("cannot watch for signals: {error}")))?;
        let progress = Arc::clone(&progress);
        let (node, job, words) = (name.to_owned(), job.clone(), context.words().join(" "));
        on_first_signal(signals, move |signal| {
            let job = lock(&progress).map_or(job, Job::Number);
            let job = JobName { node, job };
            let what = match &job.job {
                Job::Request(_) => "interrupted; the command may not have started".to_owned(),
                _ => format!("interrupted, but {} goes on", job.shown()),
            };
            let shown = job.shown();
            let mut text = format!("[arc] {what}\n      Wait: `{words} wait {shown}`\n");
            if !matches!(job.job, Job::Request(_)) {
                text += &format!("      Stop: `{words} stop {shown}`\n");
            }
            let _ = io::stderr().write_all(text.as_bytes());
            std::process::exit(exit::SIGNAL_BASE + signal);
        });
    }
    let on_start = |run| {
        progress.lock().unwrap_or_else(PoisonError::into_inner).run = Some(run);
    };
    let errand = Errand {
        peer: Peer { name, node },
        request,
        starts_jobs,
        on_start: &on_start,
        on_note: &|note| context.note(note),
    };
    let outcome = errand.run()?;
    Ok(Attended {
        node: name.to_owned(),
        job: lock(&progress).map_or(job, Job::Number),
        outcome,
    })
}

/// Prints what has come of jobs, in their order.
fn show(
    context: &Context,
    command: &'static str,
    attended: Vec<Attended>,
    is_raw: bool,
) -> Result<Response, Error> {
    let mut text = String::new();
    let mut results = Vec::new();
    let mut exits = Vec::new();
    let mut is_truncated = false;
    let mut nexts = Vec::new();
    let is_single = attended.len() == 1;
    for one in attended {
        let job = JobName {
            node: one.node.clone(),
            job: one.job,
        };
        let node = &one.node;
        let answer = match one.outcome {
            Outcome::Answer(answer) => answer,
            Outcome::Lost => {
                exits.push(exit::RUNNING);
                let shown = job.shown();
                text += &match &job.job {
                    Job::Number(number) => {
                        format!("[{node}] #{number} connection lost, the job goes on\n")
                    }
                    _ => format!(
                        "[{node}] connection lost before the start was confirmed; the command may \
                         not have started\n"
                    ),
                };
                text += &format!(
                    "[arc] Wait: `{}`\n",
                    context.command(&format!("wait {shown}"))
                );
                let (run, request) = match &job.job {
                    Job::Number(number) => (Some(*number), None),
                    Job::Request(request) => (None, Some(request.clone())),
                    Job::Name(_) => (None, None),
                };
                results.push(json!({
                    "node": node,
                    "run": run,
                    "request": request,
                    "status": "connection_lost",
                    "exit_code": null,
                }));
                let mut next = context.words();
                next.push("wait".to_owned());
                next.extend(shown.split(' ').map(str::to_owned));
                nexts.push(next);
                continue;
            }
        };
        for note in &answer.notes {
            context.note(&printable(note));
        }
        exits.push(answer.exit);
        is_truncated |= answer.is_truncated;
        nexts.extend(answer.next);
        if is_raw && answer.exit != exit::RUNNING {
            if !is_single {
                let head = answer.text.lines().next().unwrap_or_default();
                text += &format!("{}\n", printable(head));
                let _ = io::stdout().write_all(std::mem::take(&mut text).as_bytes());
            }
            raw(context, &job, None)?;
            continue;
        }
        text += &printable(&answer.text);
        if answer.exit == exit::NOT_FOUND {
            text += &format!(
                "[arc] If PATH on {node} has changed: `{}`\n",
                context.command(&format!("node refresh {node}"))
            );
        }
        if !is_single {
            text.push('\n');
        }
        results.push(answer.data);
    }
    // A failure counts more than a job that still runs.
    let failed = exits
        .iter()
        .find(|code| !matches!(**code, 0 | exit::RUNNING));
    let running = exits.iter().find(|code| **code == exit::RUNNING);
    let exit = failed.or(running).copied().unwrap_or(0);
    if context.is_json {
        let data = json!({ "exit_code": exit, "results": results });
        let mut envelope = Envelope::new(command, exit == 0, data);
        envelope.truncated = is_truncated;
        envelope.next = Some(nexts)
            .filter(|nexts| nexts.len() == 1)
            .map(|mut nexts| nexts.remove(0));
        return Ok(Response::json(&envelope, exit));
    }
    Ok(Response {
        exit,
        ..Response::said(text)
    })
}

// ----- arc start -----

pub fn start(context: &Context, args: StartArgs, has_dashes: bool) -> Result<Response, Error> {
    let (node, name) = args.job;
    let call = format!("arc start {node}:{name}");
    let ready = Ready {
        port: args.wait_port,
        http: args.wait_http,
        pattern: args.wait_pattern,
    };
    let ready = Some(ready).filter(|ready| *ready != Ready::default());
    let has_condition = ready.is_some();
    if args.wait_timeout.is_some() && !has_condition {
        let message = "--wait-timeout needs --wait-port, --wait-http or --wait-pattern";
        return Err(Error::usage(message));
    }
    let job = NewJob {
        node,
        name: Some(name),
        env_files: env_files(&args.place)?,
        ready,
        dir: args.place.dir.clone(),
        form: form(args.command, args.place, has_dashes, &call)?,
        time_limit: args.timeout.filter(|limit| !limit.is_zero()),
        wait: match has_condition {
            true => args.wait_timeout.unwrap_or(DEFAULT_READY_WAIT),
            false => GLANCE,
        },
    };
    let mut response = launch(context, "start", job, false)?;
    if response.exit == exit::RUNNING && !has_condition {
        // That is what was asked for.
        response.exit = 0;
    }
    Ok(response)
}

// ----- arc wait -----

pub fn wait(context: &Context, args: WaitArgs) -> Result<Response, Error> {
    let jobs: Vec<JobName> = match args.request {
        Some(request) => match &args.jobs[..] {
            [node] => vec![JobName {
                node: node.clone(),
                job: Job::Request(request),
            }],
            _ => {
                return Err(Error::usage(
                    "--request needs one node: arc wait NODE --request ID",
                ));
            }
        },
        None => args
            .jobs
            .iter()
            .map(|job| parse_job(job))
            .collect::<Result<_, _>>()?,
    };
    let limit = args.timeout.unwrap_or(DEFAULT_WAIT);
    let limit = Some(limit).filter(|limit| !limit.is_zero());
    let nodes = Nodes::load()?;
    let ask = |job: &JobName| -> Result<Attended, Error> {
        let node = nodes.find(&job.node)?;
        let base = context.request(&job.node, node)?;
        let request = |passed: Duration| {
            Request::Wait(request::Wait {
                context: base.clone(),
                job: job.job.clone(),
                limit_ms: limit.map(|limit| limit.saturating_sub(passed).as_millis() as u64),
            })
        };
        let attended = attend(context, (&job.node, node), job.job.clone(), false, &request);
        attended.map_err(at(&job.node))
    };
    let attended: Vec<Result<Attended, Error>> = thread::scope(|scope| {
        let threads: Vec<_> = jobs.iter().map(|job| scope.spawn(|| ask(job))).collect();
        let results = threads.into_iter().map(|thread| thread.join());
        results.map(|result| result.expect("no panic")).collect()
    });
    let attended = attended.into_iter().collect::<Result<_, _>>()?;
    show(context, "wait", attended, args.raw)
}

// ----- arc log -----

pub fn log(context: &Context, args: LogArgs) -> Result<Response, Error> {
    let LogName { job, lines } = args.log;
    let tail = args.tail.map(|count| request::Lines::Last(count.get()));
    if lines.is_some() && tail.is_some() {
        return Err(Error::usage("give either a range of lines or --tail"));
    }
    let lines = lines.or(tail);
    if args.raw {
        raw(context, &job, lines)?;
        return Ok(Response::said(String::new()));
    }
    let answer = ask(context, &job.node, |context| {
        Request::Log(request::Log {
            context,
            job: job.job.clone(),
            lines,
            is_raw: false,
        })
    })?;
    Ok(respond(context, "log", answer))
}

/// Prints a log as it is, while it comes.
fn raw(context: &Context, job: &JobName, lines: Option<request::Lines>) -> Result<(), Error> {
    let node = find(&job.node)?;
    let at = at(&job.node);
    let mut connection = context
        .connect(&job.node, &node, How::default())
        .map_err(&at)?;
    let request = Request::Log(request::Log {
        context: context.request(&job.node, &node)?,
        job: job.job.clone(),
        lines,
        is_raw: true,
    });
    connection.send(&request).map_err(&at)?;
    let mut out = io::stdout().lock();
    loop {
        match connection.from.next(None) {
            // Whoever reads this may have seen enough.
            Ok(Frame::Data(piece)) => {
                if out.write_all(&piece).is_err() {
                    return Ok(());
                }
            }
            Ok(Frame::Json(reply)) => {
                return match serde_json::from_slice(&reply) {
                    Ok(Reply::Answer(_)) => Ok(()),
                    Ok(Reply::Refused(error)) => Err(at(error)),
                    _ => Err(at(connection.why(Lost::Broken))),
                };
            }
            Ok(Frame::Alive) => {}
            Err(lost) => return Err(at(connection.why(lost))),
        }
    }
}

/// Asks one node for something that can be asked again.
fn ask(
    context: &Context,
    name: &str,
    request: impl FnOnce(request::Context) -> Request,
) -> Result<Answer, Error> {
    let node = find(name)?;
    let answer = || {
        let mut connection = context.connect(name, &node, How::default())?;
        match connection.ask(&request(context.request(name, &node)?))? {
            Reply::Answer(answer) => Ok(answer),
            _ => Err(connection.why(Lost::Broken)),
        }
    };
    answer().map_err(at(name))
}

fn respond(context: &Context, command: &'static str, answer: Answer) -> Response {
    let exit = answer.exit;
    if !context.is_json {
        return Response {
            exit,
            ..Response::said(printable(&answer.text))
        };
    }
    let mut envelope = Envelope::new(command, exit == 0, answer.data);
    envelope.truncated = answer.is_truncated;
    envelope.next = answer.next;
    Response::json(&envelope, exit)
}

// ----- arc stop -----

pub fn stop(context: &Context, args: StopArgs) -> Result<Response, Error> {
    let grace = args.grace.unwrap_or(DEFAULT_GRACE);
    // The jobs of each node, in the order in which the nodes were named.
    let mut wanted: Vec<(String, Vec<Job>)> = Vec::new();
    for given in &args.jobs {
        let (node, job) = match args.all {
            true => {
                if given.contains(['#', ':']) {
                    let message = "--all needs only the node, as in: arc stop linux --all";
                    return Err(Error::usage(message));
                }
                (given.clone(), None)
            }
            false if !given.contains(['#', ':']) => {
                return Err(Error::usage(format!(
                    "'{given}' names no job, such as {given}#12\nto stop every job of this session \
                     there: {}",
                    context.command(&format!("stop {given} --all"))
                )));
            }
            false => {
                let JobName { node, job } = parse_job(given)?;
                (node, Some(job))
            }
        };
        match wanted.iter_mut().find(|(name, _)| *name == node) {
            Some((_, jobs)) => jobs.extend(job),
            None => wanted.push((node, job.into_iter().collect())),
        }
    }
    let nodes = Nodes::load()?;
    for (node, _) in &wanted {
        nodes.find(node)?;
    }
    let mut text = String::new();
    let mut stopped = Vec::new();
    for (node, jobs) in wanted {
        let answer = ask(context, &node, |context| {
            Request::Stop(request::Stop {
                context,
                jobs,
                grace_ms: grace.as_millis() as u64,
                is_forced: args.force,
            })
        })?;
        text += &printable(&answer.text);
        if let Value::Array(jobs) = answer.data {
            stopped.extend(jobs);
        }
    }
    Ok(context.respond("stop", json!({ "jobs": stopped }), text))
}

// ----- arc status -----

pub fn status(context: &Context, args: StatusArgs) -> Result<Response, Error> {
    if let Some(job) = args.what.as_ref().filter(|what| what.contains(['#', ':'])) {
        let job = parse_job(job)?;
        let answer = ask(context, &job.node, |context| {
            Request::Status(request::Status {
                context,
                job: Some(job.job.clone()),
                has_all_sessions: true,
            })
        })?;
        return Ok(respond(context, "status", answer));
    }
    let nodes = Nodes::load()?;
    let chosen: Vec<(&String, &Node)> = match &args.what {
        Some(name) => {
            nodes.find(name)?;
            nodes
                .nodes
                .iter()
                .filter(|(other, _)| *other == name)
                .collect()
        }
        None => nodes.nodes.iter().collect(),
    };
    if chosen.is_empty() {
        let text = "[arc] no nodes yet; to add one: arc node add NAME USER@HOST\n";
        return Ok(context.respond("status", json!({ "nodes": [] }), text.to_owned()));
    }
    let probe = |name: &str, node: &Node| -> Result<(Duration, Answer), Error> {
        let how = How {
            limit: PROBE,
            ..How::default()
        };
        let mut connection = connect(&Peer { name, node }, how).map(|(connection, note)| {
            note.iter().for_each(|note| context.note(note));
            connection
        })?;
        let rtt = connection.ping()?;
        let request = Request::Status(request::Status {
            context: context.request(name, node)?,
            job: None,
            has_all_sessions: args.all_sessions,
        });
        match connection.ask(&request)? {
            Reply::Answer(answer) => Ok((rtt, answer)),
            _ => Err(connection.why(Lost::Broken)),
        }
    };
    let probed: Vec<_> = thread::scope(|scope| {
        let threads: Vec<_> = chosen
            .iter()
            .map(|(name, node)| scope.spawn(|| probe(name, node)))
            .collect();
        let results = threads.into_iter().map(|thread| thread.join());
        results.map(|result| result.expect("no panic")).collect()
    });
    let mut text = String::new();
    let mut data = Vec::new();
    let mut is_ok = true;
    for ((name, node), probed) in chosen.iter().zip(probed) {
        match probed {
            Ok((rtt, answer)) => {
                let rtt = rtt.as_millis();
                let tags = node.all_tags().join(",");
                text += &format!("[{name}] online ({rtt}ms) {tags}\n");
                text += &printable(&answer.text);
                let mut row = answer.data;
                row["node"] = json!(name);
                row["status"] = json!("online");
                row["rtt_ms"] = json!(rtt as u64);
                data.push(row);
            }
            Err(error) => {
                is_ok = false;
                let status = match error.code {
                    ErrorCode::Unreachable => "unreachable",
                    _ => "error",
                };
                let message = printable(&error.message);
                text += &format!("[{name}] {status}: {}\n", message.replace('\n', "\n  "));
                data.push(json!({ "node": name, "status": status, "error": error }));
            }
        }
    }
    let response = context.respond_with("status", is_ok, json!({ "nodes": data }), text);
    Ok(Response {
        exit: if is_ok { 0 } else { exit::FAILURE },
        ..response
    })
}

/// The names of all jobs that run on a node, whoever has started them.
pub fn running(context: &Context, name: &str, node: &Node) -> Result<Vec<String>, Error> {
    let mut connection = context.connect(name, node, How::default())?;
    let request = Request::Status(request::Status {
        context: context.request(name, node)?,
        job: None,
        has_all_sessions: true,
    });
    let Reply::Answer(answer) = connection.ask(&request)? else {
        return Err(connection.why(Lost::Broken));
    };
    let jobs = answer.data["jobs"].as_array().cloned().unwrap_or_default();
    let title = |job: &Value| {
        let name = job["job"].as_str().map(|name| format!("{name} "));
        printable(&format!("{}#{}", name.unwrap_or_default(), job["run"]))
    };
    Ok(jobs.iter().map(title).collect())
}
