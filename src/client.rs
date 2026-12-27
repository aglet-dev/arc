//! This side of a connection: opens it, installs the runner where there is none,
//! and asks for something.

use std::io;
use std::process::ChildStdin;
use std::thread;
use std::time::{Duration, Instant};

use crate::config::Node;
use crate::deploy;
use crate::model::{Error, ErrorCode, VERSION};
use crate::proto::{Hello, Lost, PROTOCOL, Receiver, Sender};
use crate::request::{Answer, Reply, Request};
use crate::transport::{Process, Reuse, Ssh};

/// For the network, the login and the start of the runner.
const PATIENCE: Duration = Duration::from_secs(30);

/// A runner that waits for a request.
pub struct Connection {
    pub to: Sender,
    pub from: Receiver,
    process: Process,
    /// From the start of `ssh` until the runner has answered.
    pub took: Duration,
}

/// Why there is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The machine answers, but this build of `arc` is not there.
    NotInstalled {
        said: String,
    },
    Error(Error),
}

/// How to open a connection.
#[derive(Debug, Clone, Copy)]
pub struct How {
    pub reuse: Reuse,
    /// Whether jobs start in it, which some systems need to know.
    pub starts_jobs: bool,
    pub limit: Duration,
}

impl Default for How {
    fn default() -> Self {
        Self {
            reuse: Reuse::Shared,
            starts_jobs: false,
            limit: PATIENCE,
        }
    }
}

impl Connection {
    /// Starts the runner and exchanges greetings.
    pub fn open(ssh: &Ssh, how: How) -> Result<Self, Failure> {
        let start = Instant::now();
        let command = deploy::runner_command(ssh.is_windows, how.starts_jobs);
        let stream = ssh.start(&command, how.reuse, false);
        let mut stream = stream.map_err(Failure::Error)?;
        let to: ChildStdin = stream.to.take().expect("it is there");
        let to = Sender::new(to);
        let from = stream.from.take().expect("it is there");
        let mut from = Receiver::after_mark(from, how.limit);
        // It may be gone, which the answer tells.
        let _ = to.send(&Hello::own());
        let hello = from.message::<Hello>(Some(start + how.limit));
        let mut process = stream.process;
        match hello {
            Ok(hello) if hello.protocol == PROTOCOL => {
                to.keep_alive();
                Ok(Self {
                    to,
                    from,
                    process,
                    took: start.elapsed(),
                })
            }
            Ok(hello) => {
                let message = format!(
                    "the runner {} there speaks another protocol than this arc {VERSION}",
                    crate::model::printable_name(&hello.version)
                );
                Err(Failure::Error(Error::new(ErrorCode::Protocol, message)))
            }
            Err(lost) => {
                let limit = match lost {
                    Lost::Late => Duration::ZERO,
                    Lost::Gone | Lost::Broken => Duration::from_secs(2),
                };
                let end = process.end(limit);
                Err(match process.failure(&end) {
                    Some(error) => Failure::Error(error),
                    None => Failure::NotInstalled { said: end.said },
                })
            }
        }
    }

    /// Sends a request that has a single answer.
    pub fn ask(&mut self, request: &Request) -> Result<Reply, Error> {
        self.send(request)?;
        self.reply(None)
    }

    /// How long a message takes there and back.
    pub fn ping(&mut self) -> Result<Duration, Error> {
        let start = Instant::now();
        self.ask(&Request::Ping)?;
        Ok(start.elapsed())
    }

    pub fn send(&mut self, request: &Request) -> Result<(), Error> {
        self.to.send(request).map_err(|error| self.lost(&error))
    }

    pub fn reply(&mut self, until: Option<Instant>) -> Result<Reply, Error> {
        match self.from.message(until) {
            Ok(Reply::Refused(error)) => Err(error),
            Ok(reply) => Ok(reply),
            Err(lost) => Err(self.why(lost)),
        }
    }

    fn lost(&mut self, error: &io::Error) -> Error {
        // An answer may have come before that, such as why it has given up.
        match self.from.message(Some(Instant::now())) {
            Ok(Reply::Refused(error)) => error,
            _ => Error::new(
                ErrorCode::Unreachable,
                format!("the connection was lost: {error}"),
            ),
        }
    }

    /// What has gone wrong, in words.
    pub fn why(&mut self, lost: Lost) -> Error {
        match lost {
            Lost::Broken => {
                Error::new(ErrorCode::Protocol, "the runner has sent something unknown")
            }
            Lost::Late => Error::new(ErrorCode::Unreachable, "no answer in time"),
            Lost::Gone => {
                let end = self.process.end(Duration::from_millis(500));
                self.process.failure(&end).unwrap_or_else(|| {
                    let said = match end.said.is_empty() {
                        true => "without a reason".to_owned(),
                        false => format!(": {}", end.said),
                    };
                    Error::new(ErrorCode::Io, format!("the runner has ended {said}"))
                })
            }
        }
    }

    /// Ends the connection, although the other side may not see that at once.
    pub fn cut(self) {
        drop(self);
    }
}

/// A node, with what it is called here.
pub struct Peer<'a> {
    pub name: &'a str,
    pub node: &'a Node,
}

/// Connects to a node, and installs the runner first if it is not there. The
/// second value says so.
pub fn connect(peer: &Peer, how: How) -> Result<(Connection, Option<String>), Error> {
    let mut ssh = peer.node.ssh()?;
    match Connection::open(&ssh, how) {
        Ok(connection) => return Ok((connection, None)),
        Err(Failure::Error(error)) => return Err(error),
        Err(Failure::NotInstalled { .. }) => {}
    }
    // The machine may be another one than before.
    let platform = deploy::detect(&ssh)?;
    ssh.is_windows = platform.is_windows();
    deploy::install(&ssh, platform, None)?;
    let note = format!("installed runner {VERSION} on {}", peer.name);
    Ok((open_installed(&ssh, how)?, Some(note)))
}

/// Where the runner has been installed before.
pub fn open_installed(ssh: &Ssh, how: How) -> Result<Connection, Error> {
    Connection::open(ssh, how).map_err(|failure| match failure {
        Failure::Error(error) => error,
        Failure::NotInstalled { said } => {
            let message = format!("the runner is installed, but it does not start: {said}");
            Error::new(ErrorCode::Deploy, message)
        }
    })
}

// ----- Jobs, whatever happens to the connection -----

/// How long to try again after the connection was lost.
const RECONNECT: Duration = Duration::from_secs(10);
/// Between two tries.
const PAUSE: Duration = Duration::from_millis(300);

/// Something that can be asked again in a new connection, with the time that has
/// passed since the first one.
pub struct Errand<'a> {
    pub peer: Peer<'a>,
    pub request: &'a dyn Fn(Duration) -> Request,
    pub starts_jobs: bool,
    /// Asked right before the first request goes out, which is the last moment to
    /// leave it at that.
    pub may_start: &'a dyn Fn() -> bool,
    /// Told the number of the job as soon as that is known.
    pub on_start: &'a dyn Fn(u64),
    /// Told what is no part of the result.
    pub on_note: &'a dyn Fn(&str),
}

/// What has come of it.
pub enum Outcome {
    Answer(Answer),
    /// The connection is gone and does not come back. The job goes on, if it has
    /// started.
    Lost,
    /// There was a connection, but nothing was to start any more.
    NotStarted,
}

impl Errand<'_> {
    /// An error means that nothing has started, unless it comes from the runner.
    pub fn run(&self) -> Result<Outcome, Error> {
        let start = Instant::now();
        let how = How {
            starts_jobs: self.starts_jobs,
            ..How::default()
        };
        let (mut connection, note) = connect(&self.peer, how)?;
        if let Some(note) = note {
            (self.on_note)(&note);
        }
        if !(self.may_start)() {
            return Ok(Outcome::NotStarted);
        }
        loop {
            if let Some(answer) = self.attend(&mut connection, start.elapsed())? {
                return Ok(Outcome::Answer(answer));
            }
            connection.cut();
            match self.connect_again()? {
                Some(next) => connection = next,
                None => return Ok(Outcome::Lost),
            }
        }
    }

    /// `None` if the connection was lost.
    fn attend(
        &self,
        connection: &mut Connection,
        passed: Duration,
    ) -> Result<Option<Answer>, Error> {
        if connection.to.send(&(self.request)(passed)).is_err() {
            return Ok(None);
        }
        loop {
            match connection.from.message(None) {
                Ok(Reply::Started { run }) => (self.on_start)(run),
                Ok(Reply::Answer(answer)) => return Ok(Some(answer)),
                Ok(Reply::Refused(error)) => return Err(error),
                Ok(_) | Err(Lost::Broken) => return Err(connection.why(Lost::Broken)),
                Err(Lost::Gone | Lost::Late) => return Ok(None),
            }
        }
    }

    fn connect_again(&self) -> Result<Option<Connection>, Error> {
        let ssh = self.peer.node.ssh()?;
        let until = Instant::now() + RECONNECT;
        loop {
            let limit = until.saturating_duration_since(Instant::now());
            if limit.is_zero() {
                return Ok(None);
            }
            let how = How {
                // What was there before may not know yet that it is dead.
                reuse: Reuse::Fresh,
                starts_jobs: self.starts_jobs,
                limit,
            };
            if let Ok(connection) = Connection::open(&ssh, how) {
                return Ok(Some(connection));
            }
            thread::sleep(PAUSE.min(until.saturating_duration_since(Instant::now())));
        }
    }
}
