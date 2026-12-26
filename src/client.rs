//! This side of a connection: opens it, installs the runner where there is none,
//! and asks for something.

use std::io;
use std::process::ChildStdin;
use std::time::{Duration, Instant};

use crate::config::Node;
use crate::deploy;
use crate::model::{Error, ErrorCode, VERSION};
use crate::proto::{Hello, Lost, PROTOCOL, Receiver, Sender};
use crate::request::{Reply, Request};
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
        let command = deploy::runner_command(how.starts_jobs);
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
    let ssh = peer.node.ssh()?;
    match Connection::open(&ssh, how) {
        Ok(connection) => return Ok((connection, None)),
        Err(Failure::Error(error)) => return Err(error),
        Err(Failure::NotInstalled { .. }) => {}
    }
    // The machine may be another one than before.
    let platform = deploy::detect(&ssh)?;
    deploy::install(&ssh, platform, None)?;
    let note = format!("installed runner {VERSION} on {}", peer.name);
    Ok((open_installed(&ssh, how)?, Some(note)))
}

/// Right after an installation.
pub fn open_installed(ssh: &Ssh, how: How) -> Result<Connection, Error> {
    Connection::open(ssh, how).map_err(|failure| match failure {
        Failure::Error(error) => error,
        Failure::NotInstalled { said } => {
            let message = format!("the runner was installed, but it does not start: {said}");
            Error::new(ErrorCode::Deploy, message)
        }
    })
}
