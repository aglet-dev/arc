//! Asks the login shell for its variables.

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

use super::{Environment, Variables, own};
use crate::files;

/// The hidden command that writes its own variables into a file.
pub const COMMAND: &str = "__environment";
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
pub fn read() -> Environment {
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
