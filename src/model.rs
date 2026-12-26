//! Error codes, exit codes and the JSON envelope shared by every command. They
//! have the same form as in `ash`.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Version of the JSON envelope. Within 1.x, fields are only ever added.
pub const SCHEMA_VERSION: u32 = 1;

pub use ash::model::exit;

/// That of this build, which is also the name of its folder on other machines.
pub const VERSION: &str = env!("ARC_VERSION");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Usage,
    /// A command line that only a shell can run.
    UnsupportedSyntax,
    /// `nodes.toml` cannot be read or written.
    Config,
    /// No node has this name, or another one has it already.
    Node,
    /// The network or the machine does not answer.
    Unreachable,
    /// `ssh` would have to ask something, such as a password.
    Login,
    /// The system of the node is not one of those that `arc` runs on.
    Platform,
    /// The runner cannot be installed.
    Deploy,
    /// The other side does not speak as expected.
    Protocol,
    /// Jobs would end together with the connection.
    Survival,
    /// A directory that is missing or is none.
    Directory,
    /// A file of `--env-file` is missing, or something in it is not clear.
    EnvFile,
    /// There is no such job, file or request.
    NotFound,
    /// A job with this name still runs, or a push into the same directory.
    Running,
    /// Another program has the port that a job or a forward is to listen on.
    Port,
    /// The ssh server of the node forwards no connection to this port.
    Forward,
    /// The job belongs to another session.
    Owner,
    /// Files were changed on the side that they are written to.
    Conflict,
    /// A path that leads out of its directory, or that cannot be written.
    Path,
    /// Files changed while they were read.
    Changed,
    /// What is kept about jobs or pushes cannot be used, such as a record that only
    /// a newer version can read.
    State,
    Io,
}

/// What to do about something that only a newer version can read. The program here
/// has installed the one on the other side, so this holds for both.
pub const UPDATE: &str = concat!(
    "\nthis is arc ",
    env!("ARC_VERSION"),
    "; update it on the machine where you call it"
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Error {
    pub code: ErrorCode,
    pub message: String,
}

impl Error {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Usage, message)
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Io, message)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<ash::model::Error> for Error {
    fn from(error: ash::model::Error) -> Self {
        use ash::model::ErrorCode as Code;

        let code = match error.code {
            Code::Usage => ErrorCode::Usage,
            Code::UnsupportedSyntax => ErrorCode::UnsupportedSyntax,
            Code::Directory => ErrorCode::Directory,
            Code::EnvFile => ErrorCode::EnvFile,
            Code::NotFound => ErrorCode::NotFound,
            Code::Running => ErrorCode::Running,
            Code::Port => ErrorCode::Port,
            Code::Session => ErrorCode::State,
            _ => ErrorCode::Io,
        };
        let mut message = error.message;
        if code == ErrorCode::State && message.contains("a newer version") {
            message += UPDATE;
        }
        Self::new(code, message)
    }
}

/// The JSON object every command prints under `--json`. All keys are always
/// present; those that do not apply are `null`.
#[derive(Debug, Serialize)]
pub struct Envelope<T> {
    pub schema: u32,
    /// Whether the exit code is 0.
    pub ok: bool,
    /// `None` when the arguments did not name a known command.
    pub command: Option<&'static str>,
    pub data: Option<T>,
    pub truncated: bool,
    pub next: Option<Vec<String>>,
    pub error: Option<Error>,
}

impl<T: Serialize> Envelope<T> {
    pub fn new(command: &'static str, ok: bool, data: T) -> Self {
        Self {
            schema: SCHEMA_VERSION,
            ok,
            command: Some(command),
            data: Some(data),
            truncated: false,
            next: None,
            error: None,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("result data serializes to JSON")
    }
}

impl Envelope<()> {
    pub fn failure(command: Option<&'static str>, error: Error) -> Self {
        Self {
            schema: SCHEMA_VERSION,
            ok: false,
            command,
            data: None,
            truncated: false,
            next: None,
            error: Some(error),
        }
    }
}

/// Text from another machine, without anything that could control a terminal.
pub fn printable(text: &str) -> String {
    let is_allowed = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    text.chars().filter(is_allowed).collect()
}

/// The same for a name, which stays on its line.
pub fn printable_name(name: &str) -> String {
    let sign = |c: char| if c.is_control() { '\u{fffd}' } else { c };
    name.chars().map(sign).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_from_elsewhere_controls_nothing() {
        assert_eq!(printable("a\x1b[2J\tb\r\n"), "a[2J\tb\n");
        assert_eq!(printable_name("a\nb\x1b"), "a\u{fffd}b\u{fffd}");
    }
}
