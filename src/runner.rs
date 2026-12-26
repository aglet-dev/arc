//! The side on the other machine. `ssh` starts it for one request, and it ends
//! with the connection. Nothing listens there, and nothing stays but the jobs.

use std::io::{self, BufReader, Read, Write};
use std::process::ExitCode;

use crate::deploy;
use crate::files;
use crate::model::Error;
use crate::proto::{Hello, MARK, PROTOCOL, Receiver, Sender, read_message};
use crate::remote_env;
use crate::request::{Machine, Refresh, Reply, Request};
use crate::survival;

/// The two sides of the connection, once it is known what is wanted.
pub struct Client {
    pub to: Sender,
    pub from: Receiver,
}

/// `arc runner --stdio`
pub fn main(starts_jobs: bool) -> ExitCode {
    if starts_jobs {
        survival::enter_scope(&["runner", "--stdio", "--jobs"]);
    }
    match serve(BufReader::new(io::stdin()), io::stdout()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("arc runner: {error}");
            ExitCode::FAILURE
        }
    }
}

fn serve(
    mut from: impl Read + Send + 'static,
    to: impl Write + Send + 'static,
) -> io::Result<()> {
    let to = Sender::new(to);
    to.raw(MARK)?;
    to.send(&Hello::own())?;
    let Some(hello) = read_message::<Hello>(&mut from)? else {
        return Ok(());
    };
    if hello.protocol != PROTOCOL {
        // The client sees that too, and says so.
        return Ok(());
    }
    let request = loop {
        match read_message::<Request>(&mut from)? {
            None => return Ok(()),
            Some(Request::Ping) => to.send(&Reply::Pong)?,
            Some(request) => break request,
        }
    };
    deploy::note_use();
    let reply = answer(request, &to, from).unwrap_or_else(|error| Some(Reply::Refused(error)));
    if let Some(reply) = reply {
        to.send(&reply)?;
    }
    Ok(())
}

/// `None` if everything was sent already.
fn answer(
    request: Request,
    to: &Sender,
    _from: impl Read + Send + 'static,
) -> Result<Option<Reply>, Error> {
    let reply = match request {
        Request::Ping => Reply::Pong,
        Request::Refresh(request) => {
            to.keep_alive();
            Reply::Machine(refresh(&request)?)
        }
        Request::Leave(request) => Reply::Left {
            process: survival::leave(request.is_scoped)?,
        },
        Request::Look { process } => Reply::Looked(survival::look(&process)?),
        Request::UseScope { on } => {
            survival::use_scope(on)?;
            Reply::Done
        }
    };
    Ok(Some(reply))
}

fn refresh(request: &Refresh) -> Result<Machine, Error> {
    let environment = remote_env::refresh()?;
    let home = files::home()?;
    let workdir = files::expand(request.workdir.as_ref(), &home, &home);
    let names = environment.variables.iter();
    Ok(Machine {
        has_workdir: workdir.is_dir(),
        workdir: workdir.to_string_lossy().into_owned(),
        variables: names
            .map(|(name, _)| name.shown().into_owned())
            .collect(),
        problem: environment.problem,
    })
}

