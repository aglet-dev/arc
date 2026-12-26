//! What a client asks for, and what a runner answers. Both are the same build of
//! `arc`, so this can change with every version.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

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
    Look { process: String },
    /// Jobs start in a scope of the user manager of systemd from now on, or not.
    UseScope { on: bool },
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
