//! The commands of `arc`, one after the other: from their options to what is
//! printed.

pub mod node;

use std::io::{self, Write};
use std::process::ExitCode;

use arc::client::{Connection, How, Peer, connect};
use arc::config::{Node, Nodes};
use arc::model::{Envelope, Error, ErrorCode, exit};
use serde::Serialize;

/// What every command needs to know about the call.
pub struct Context {
    pub is_json: bool,
}

impl Context {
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
        Self {
            error: format!("[arc] {error}\n"),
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
