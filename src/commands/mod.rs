//! The commands of `arc`, one after the other: from their options to what is
//! printed.

pub mod files;
pub mod forward;
pub mod jobs;
pub mod node;
pub mod report;
pub mod several;

use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use arc::bound;
use arc::caller::caller;
use arc::client::{Connection, How, Peer, connect};
use arc::config::{Node, Nodes};
use arc::model::{Envelope, Error, ErrorCode, exit};
use arc::request;
use serde::Serialize;

/// What every command needs to know about the call.
pub struct Context {
    pub is_json: bool,
    pub max_chars: Option<NonZeroUsize>,
    /// What `--session` was given.
    pub session: Option<String>,
    /// Where `arc` was called. Empty if that directory is gone.
    pub current: PathBuf,
    /// The words of this call of `arc run` without the nodes.
    pub rest_of_run: Vec<String>,
}

impl Context {
    /// The words that a command for the same session starts with.
    pub fn words(&self) -> Vec<String> {
        let session = self.session.iter();
        let session = session.flat_map(|id| ["--session".to_owned(), id.clone()]);
        std::iter::once("arc".to_owned()).chain(session).collect()
    }

    /// A command to print, such as `arc wait linux#12`.
    pub fn command(&self, rest: &str) -> String {
        format!("{} {rest}", self.words().join(" "))
    }

    /// A path of this machine, which may start with a name of `ash bind`.
    pub fn local(&self, given: &Path) -> Result<PathBuf, Error> {
        let local = bound::local(given, self.session.as_deref())?;
        if let Some(note) = &local.note {
            self.note(note);
        }
        Ok(local.path)
    }

    /// What a runner needs to know about the call.
    pub fn request(&self, name: &str, node: &Node) -> Result<request::Context, Error> {
        Ok(request::Context {
            node: name.to_owned(),
            workdir: node.workdir().to_owned(),
            caller: caller(self.session.as_deref(), &self.current)?,
            words: self.words(),
            is_json: self.is_json,
            max_chars: self.max_chars.map(NonZeroUsize::get),
        })
    }

    /// The answer of a command that prints either one or the other.
    pub fn respond(&self, command: &'static str, data: impl Serialize, text: String) -> Response {
        self.respond_with(command, true, data, text)
    }

    /// The same, although not all is as it should be. The caller sees to the exit
    /// code.
    pub fn respond_with(
        &self,
        command: &'static str,
        ok: bool,
        data: impl Serialize,
        text: String,
    ) -> Response {
        match self.is_json {
            true => Response::json(&Envelope::new(command, ok, data), 0),
            false => Response::said(text),
        }
    }

    /// Connects to a node, and tells if that has installed something.
    pub fn connect(&self, name: &str, node: &Node, how: How) -> Result<Connection, Error> {
        let (connection, note) = connect(&Peer { name, node }, how)?;
        if let Some(note) = note {
            self.note(&note);
        }
        Ok(connection)
    }

    /// Something that is no part of the result.
    pub fn note(&self, note: &str) {
        let _ = writeln!(io::stderr(), "[arc] {note}");
    }
}

/// What is printed, and the exit code.
pub struct Response {
    pub out: String,
    pub error: String,
    pub exit: i32,
}

impl Response {
    pub fn said(text: String) -> Self {
        Self {
            out: text,
            error: String::new(),
            exit: 0,
        }
    }

    pub fn json(envelope: &Envelope<impl Serialize>, exit: i32) -> Self {
        Self {
            exit,
            ..Self::said(envelope.to_json() + "\n")
        }
    }

    /// `arc` itself has failed.
    pub fn refused(command: Option<&'static str>, error: Error, is_json: bool) -> Self {
        if is_json {
            return Self::json(&Envelope::failure(command, error), exit::FAILURE);
        }
        let nothing = match command {
            Some("run" | "start") => "nothing was run: ",
            _ => "",
        };
        Self {
            error: format!("[arc] {nothing}{error}\n"),
            exit: exit::FAILURE,
            ..Self::said(String::new())
        }
    }

    pub fn print(self) -> ExitCode {
        // Whether anyone reads this changes nothing.
        let _ = io::stdout().write_all(self.out.as_bytes());
        let _ = io::stderr().write_all(self.error.as_bytes());
        std::process::exit(self.exit)
    }
}

/// Puts the name of the node before what has gone wrong with it.
pub fn at(name: &str) -> impl Fn(Error) -> Error {
    let name = name.to_owned();
    move |error| {
        let kind = match error.code {
            ErrorCode::Unreachable => "unreachable: ",
            _ => "",
        };
        Error::new(error.code, format!("{name}: {kind}{error}"))
    }
}

pub fn find(name: &str) -> Result<Node, Error> {
    Nodes::load()?.find(name).cloned()
}
