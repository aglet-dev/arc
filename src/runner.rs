//! The side on the other machine. `ssh` starts it for one request, and it ends
//! with the connection. Nothing listens there, and nothing stays but the jobs.

use std::io::{self, BufReader, Read, Write};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use crate::deploy;
use crate::files;
use crate::jobs::Jobs;
use crate::model::Error;
use crate::proto::{Hello, MARK, PROTOCOL, Receiver, Sender, read_message};
use crate::remote_env;
use crate::request::{Answer, Machine, Refresh, Reply, Request, Run};
use crate::survival;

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
    from: impl Read + Send + 'static,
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
        Request::Run(request) => Reply::Answer(run(request, to, from)?),
        Request::Wait(request) => {
            end_with(to, from);
            let jobs = Jobs::open(request.context)?;
            let number = jobs.number(&request.job)?;
            let limit = request.limit_ms.map(Duration::from_millis);
            Reply::Answer(jobs.wait(number, limit, true)?)
        }
        Request::Log(request) => {
            end_with(to, from);
            let jobs = Jobs::open(request.context.clone())?;
            Reply::Answer(match request.is_raw {
                true => jobs.raw(&request, &mut Pieces::new(to))?,
                false => jobs.log(&request)?,
            })
        }
        Request::Stop(request) => {
            // It goes on to the end, also without the client.
            to.keep_alive();
            let jobs = Jobs::open(request.context.clone())?;
            Reply::Answer(jobs.stop(&request)?)
        }
        Request::Status(request) => {
            end_with(to, from);
            let jobs = Jobs::open(request.context.clone())?;
            Reply::Answer(jobs.status(&request)?)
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


/// Lets the client know that this side is there, and ends this process with the
/// connection. Only for what may break off at any moment.
fn end_with(to: &Sender, from: impl Read + Send + 'static) {
    to.keep_alive();
    let mut from = Receiver::new(from);
    thread::spawn(move || {
        while from.next(None).is_ok() {}
        std::process::exit(0);
    });
}

fn run(request: Run, to: &Sender, from: impl Read + Send + 'static) -> Result<Answer, Error> {
    let environment = remote_env::known()?;
    // SAFETY: nothing has started a thread in this process yet.
    unsafe { environment.apply() };
    let jobs = Jobs::open(request.context.clone())?;
    // Once it has begun, it goes on to the end, whatever becomes of the client.
    let number = jobs.start(&request)?;
    // The client may be gone. The job is not.
    let _ = to.send(&Reply::Started { run: number });
    end_with(to, from);
    let wait = Duration::from_millis(request.wait_ms);
    let mut answer = jobs.wait(number, Some(wait), false)?;
    answer.notes.extend(environment.problem);
    Ok(answer)
}

/// Sends a log in pieces of a good size.
struct Pieces<'a> {
    to: &'a Sender,
    waiting: Vec<u8>,
}

impl<'a> Pieces<'a> {
    const SIZE: usize = 64 << 10;

    fn new(to: &'a Sender) -> Self {
        Self {
            to,
            waiting: Vec::new(),
        }
    }
}

impl Write for Pieces<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.waiting.extend(bytes);
        if self.waiting.len() >= Self::SIZE {
            self.flush()?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let waiting = std::mem::take(&mut self.waiting);
        match waiting.is_empty() {
            true => Ok(()),
            false => self.to.data(&waiting),
        }
    }
}
