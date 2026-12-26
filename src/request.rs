//! What a client asks for, and what a runner answers. Both are the same build of
//! `arc`, so this can change with every version.

use std::collections::BTreeMap;
use std::fmt;

use ash::text::Text;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::Error;

/// The first message after the greeting. There is one for each connection, and pings
/// before it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    /// Only to measure the time. The one before the real request.
    Ping,
    /// Reads the variables of the login shell again, and tells about the machine.
    Refresh(Refresh),
    /// Leaves a process behind, to see whether it outlives the connection.
    Leave(Leave),
    /// Whether it is still there. Ends it.
    Look {
        process: String,
    },
    /// Jobs start in a scope of the user manager of systemd from now on, or not.
    UseScope {
        on: bool,
    },
    /// Starts a job, unless this very request has done so before, and waits for it.
    Run(Run),
    Wait(Wait),
    Log(Log),
    Stop(Stop),
    Status(Status),
}

/// Who asks, about which node, and how to print the answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Context {
    /// What the node is called on the machine of the client.
    pub node: String,
    pub workdir: String,
    pub caller: Caller,
    /// The words that a command for this session starts with, such as `arc`.
    pub words: Vec<String>,
    pub is_json: bool,
    pub max_chars: Option<usize>,
}

/// The session that a job belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caller {
    /// Stands for the machine, whatever its name is.
    pub client: String,
    pub host: String,
    pub session: String,
}

impl Caller {
    pub fn is_same(&self, other: &Self) -> bool {
        (&self.client, &self.session) == (&other.client, &other.session)
    }
}

/// `session claude-0b1c on lins-mac`
impl fmt::Display for Caller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "session {} on {}", self.session, self.host)
    }
}

/// The three ways to write a command, as in `ash`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    Program(Vec<Text>),
    Line(String),
    Shell(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub context: Context,
    /// Stands for this one execution, however often it is sent.
    pub request: String,
    /// Only for `arc start`.
    pub name: Option<String>,
    pub dir: Option<String>,
    pub form: Form,
    /// Of the node.
    pub env: Variables,
    /// `None` for a service.
    pub time_limit_ms: Option<u64>,
    /// How long to wait for the end.
    pub wait_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wait {
    pub context: Context,
    pub job: Job,
    /// `None` for as long as it takes.
    pub limit_ms: Option<u64>,
}

/// How a call names a job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Job {
    Number(u64),
    Name(String),
    Request(String),
}

/// Which lines of a log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lines {
    /// First and last one. The second can be left open.
    Range(usize, Option<usize>),
    Last(usize),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Log {
    pub context: Context,
    pub job: Job,
    pub lines: Option<Lines>,
    /// Sends the log itself in pieces before the answer.
    pub is_raw: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stop {
    pub context: Context,
    /// Every job of the session if there is none.
    pub jobs: Vec<Job>,
    pub grace_ms: u64,
    /// Also those of other sessions.
    pub is_forced: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub context: Context,
    /// Only this one.
    pub job: Option<Job>,
    pub has_all_sessions: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Refresh {
    pub workdir: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Leave {
    pub is_scoped: bool,
}

/// What a machine is like.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    /// The whole path, and whether there is such a directory.
    pub workdir: String,
    pub has_workdir: bool,
    /// Names of the variables of the login shell.
    pub variables: Vec<String>,
    /// Why they are only those that `ssh` gives.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    /// Nothing was done, or not all of it.
    Refused(Error),
    Pong,
    Machine(Machine),
    /// Stands for the process that was left.
    Left {
        process: String,
    },
    Looked(Looked),
    Done,
    /// The job runs, and nothing that becomes of the connection changes that.
    Started {
        run: u64,
    },
    Answer(Answer),
}

/// What a command prints, made on the other side.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    /// Empty with `--json`.
    pub text: String,
    /// For the standard error.
    pub notes: Vec<String>,
    pub exit: i32,
    /// `null` without `--json`.
    pub data: Value,
    pub is_truncated: bool,
    /// The command to go on with.
    pub next: Option<Vec<String>>,
}

/// What has become of a process that was left behind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Looked {
    pub is_alive: bool,
    /// Whether the user manager of systemd goes on without a login. `None` if
    /// there is none.
    pub lingers: Option<bool>,
    pub user: String,
}

/// Variables by their names.
pub type Variables = BTreeMap<String, String>;
