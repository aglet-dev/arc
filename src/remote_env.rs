//! The variables that a login shell sets, such as a `PATH` with `~/.cargo/bin`.
//! A command that comes through `ssh` does not get them. They are read once and
//! kept.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use ash::text::Text;
use serde::{Deserialize, Serialize};

use crate::files;
use crate::model::Error;

/// The hidden command that writes its own variables into a file.
pub const COMMAND: &str = "__environment";
const FILE: &str = "environment.json";
/// For everything that a shell does at its start.
const LIMIT: Duration = Duration::from_secs(10);
/// For the first try, which is also an interactive one.
const FIRST_LIMIT: Duration = Duration::from_secs(6);

/// These belong to one shell or to one connection, and mean nothing to others.
const OWN: [&str; 13] = [
    "_",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "SSH_CLIENT",
    "SSH_CONNECTION",
    "SSH_TTY",
    "XDG_SESSION_ID",
    "XDG_SESSION_TYPE",
    "XDG_SESSION_CLASS",
    "INVOCATION_ID",
    "SYSTEMD_EXEC_PID",
    ash::process::MARK,
];
/// Those of this connection count, if it has them.
const OF_CONNECTION: [&str; 3] = [
    "SSH_AUTH_SOCK",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
];

type Variables = Vec<(Text, Text)>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Environment {
    pub variables: Variables,
    /// Why they are not those of the login shell.
    pub problem: Option<String>,
}

fn path() -> Result<PathBuf, Error> {
    Ok(files::state()?.join(FILE))
}

/// What was read the last time, or is read now.
pub fn known() -> Result<Environment, Error> {
    match files::load(&path()?) {
        Ok(Some(environment)) => Ok(environment),
        // A damaged file is written anew.
        Ok(None) | Err(_) => refresh(),
    }
}

/// Reads the variables again and keeps them. Those of a shell that fails are not
/// kept, so the next call tries once more.
pub fn refresh() -> Result<Environment, Error> {
    let path = path()?;
    let environment = read();
    match environment.problem {
        None => files::save(&path, &environment)?,
        Some(_) => drop(fs::remove_file(&path)),
    }
    Ok(environment)
}

fn read() -> Environment {
    // `sshd` sets it to what the system has for the user.
    let shell = env::var_os("SHELL").map(PathBuf::from);
    let shell = shell.filter(|shell| shell.is_file());
    let shell = shell.or_else(|| files::account().map(|account| account.shell));
    let shell = shell.unwrap_or_else(|| "/bin/sh".into());
    let start = Instant::now();
    // Many programs only write into the file of interactive shells, and some of
    // these files start something else that never ends.
    let tries = [
        (&["-l", "-i", "-c"][..], FIRST_LIMIT),
        (&["-l", "-c"][..], LIMIT),
        // Some, such as tcsh, do not take `-l` together with anything else.
        (&["-c"][..], LIMIT),
    ];
    let mut problem = String::new();
    for (options, limit) in tries {
        match ask(&shell, options, start + limit) {
            Ok(variables) => {
                let variables = variables.into_iter().filter(|(name, _)| is_shared(name));
                return Environment {
                    variables: variables.collect(),
                    problem: None,
                };
            }
            Err(error) => problem = error.to_string(),
        }
    }
    Environment {
        variables: own(),
        problem: Some(format!(
            "the variables of the login shell are not known, so commands may not find every \
             program: {} {problem}",
            shell.display()
        )),
    }
}

fn is_shared(name: &Text) -> bool {
    !OWN.iter().any(|own| name.as_os_str() == *own)
}

fn own() -> Variables {
    env::vars_os()
        .map(|(name, value)| (Text(name), Text(value)))
        .collect()
}

/// Lets a shell start this program, which writes down what it was given. What
/// the shell prints does not matter then.
fn ask(shell: &Path, options: &[&str], until: Instant) -> io::Result<Variables> {
    let file = files::state().map_err(io::Error::other)?;
    let file = file.join(format!("environment-{}", files::unique()));
    let program = files::program()?;
    let line = [program.as_os_str(), OsStr::new(COMMAND), file.as_os_str()];
    let mut command = Command::new(shell);
    command
        .args(options)
        .arg(ash::text::command_line(&line))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // To end it with all that it has started.
        .process_group(0);
    let mut child = command.spawn()?;
    let result = loop {
        // It is there before the shell has ended, which may take longer.
        if let Ok(Some(variables)) = files::load(&file) {
            break Ok(variables);
        }
        if let Some(status) = child.try_wait()? {
            // The file may have come between the two looks.
            let found = files::load(&file).ok().flatten();
            break found.ok_or_else(|| io::Error::other(format!("has ended with {status}")));
        }
        if Instant::now() >= until {
            break Err(io::Error::other("did not get ready in time"));
        }
        thread::sleep(Duration::from_millis(5));
    };
    // SAFETY: takes numbers only. The child was not waited for unless it has
    // ended, and then nobody else can have the number of its group yet.
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    let _ = child.wait();
    let _ = fs::remove_file(&file);
    result
}

/// What the hidden command does.
pub fn main(file: Option<OsString>) -> io::Result<()> {
    let file = file.ok_or_else(|| io::Error::other("there is no file to write to"))?;
    files::replace(Path::new(&file), &serde_json::to_vec(&own())?)
}

impl Environment {
    /// Takes the place of the variables that this process has, for everything
    /// that it starts from now on.
    ///
    /// # Safety
    ///
    /// There must be no other thread.
    pub unsafe fn apply(&self) {
        let own: Vec<(OsString, OsString)> = env::vars_os().collect();
        for (name, _) in &own {
            // SAFETY: the caller has said that nobody else looks at them.
            unsafe { env::remove_var(name) };
        }
        let of_connection = |name: &OsStr| OF_CONNECTION.iter().any(|own| name == *own);
        let own = own.iter().filter(|(name, _)| of_connection(name));
        let kept = self.variables.iter();
        // The socket of an agent is gone with its connection.
        let kept = kept.filter(|(name, _)| name.as_os_str() != "SSH_AUTH_SOCK");
        let kept = kept.map(|(name, value)| (&name.0, &value.0));
        for (name, value) in kept.chain(own.map(|(name, value)| (name, value))) {
            // SAFETY: as before.
            unsafe { env::set_var(name, value) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_of_the_first_version_are_known() {
        let known: Environment =
            files::check_format(include_str!("../tests/formats/0.1.0/environment.json"));
        assert_eq!(known.variables.len(), 2);
    }
}
