//! Reaches another machine. All that the rest needs is a program there, and a
//! stream of bytes to it and from it.
//!
//! `ssh` of the system does this, with everything that the user has set up for
//! it. `arc` never sees a password or a key.

use std::ffi::OsString;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::files;
use crate::model::{Error, ErrorCode, printable};

/// For the network. A login shell may take longer.
const CONNECT_SECONDS: u32 = 10;
/// How long a connection stays open for the next call.
const KEEP_SECONDS: u32 = 120;
/// Kept of what `ssh` says.
const MAX_SAID: usize = 8 << 10;
/// Exit code of `ssh` if the connection fails.
const FAILED: i32 = 255;

/// Whether a connection may be one that is already there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reuse {
    /// Or it stays there for others.
    Shared,
    /// One of its own. What was there before may be dead.
    Fresh,
}

/// A machine as `ssh` knows it.
#[derive(Debug, Clone)]
pub struct Ssh {
    /// `user@host`, or a `Host` of `~/.ssh/config`.
    pub destination: String,
}

impl Ssh {
    pub fn new(destination: &str) -> Result<Self, Error> {
        let is_wrong = |c: char| c.is_whitespace() || c.is_control();
        if destination.is_empty() || destination.starts_with('-') || destination.contains(is_wrong)
        {
            return Err(Error::usage(format!(
                "'{}' is no destination for ssh, such as build@10.0.0.7 or a Host of \
                 ~/.ssh/config",
                printable(destination)
            )));
        }
        Ok(Self {
            destination: destination.to_owned(),
        })
    }

    /// Starts a program there. The text is for a shell that nobody knows, so it
    /// has to be one that all of them understand in the same way.
    pub fn start(&self, command: &str, reuse: Reuse, compress: bool) -> Result<Stream, Error> {
        let mut ssh = Command::new("ssh");
        ssh.args(["-T", "-o", "BatchMode=yes"])
            .arg("-o")
            .arg(format!("ConnectTimeout={CONNECT_SECONDS}"))
            .args(["-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=3"])
            // These are for people who log in, or would get in the way.
            .args(["-o", "RemoteCommand=none", "-o", "ClearAllForwardings=yes"])
            .args(["-o", "LogLevel=ERROR"]);
        if compress {
            ssh.args(["-o", "Compression=yes"]);
        }
        ssh.args(self.sharing(reuse)?);
        ssh.arg("--").arg(&self.destination).arg(command);
        ssh.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // A Ctrl-C is for `arc`, which still has something to say then.
        std::os::unix::process::CommandExt::process_group(&mut ssh, 0);
        let mut child = ssh.spawn().map_err(cannot_start)?;
        let to = child.stdin.take().expect("it was asked for");
        let from = child.stdout.take().expect("it was asked for");
        let error = child.stderr.take().expect("it was asked for");
        let said = Arc::new(Mutex::new(Vec::new()));
        let listener = thread::spawn({
            let said = Arc::clone(&said);
            move || listen(error, &said)
        });
        Ok(Stream {
            to: Some(to),
            from: Some(from),
            process: Process {
                child,
                said,
                listener: Some(listener),
                destination: self.destination.clone(),
            },
        })
    }

    /// The options that let one connection serve several calls, unless the user
    /// has already seen to that.
    fn sharing(&self, reuse: Reuse) -> Result<Vec<OsString>, Error> {
        let option = |name: &str, value: OsString| {
            let mut option = OsString::from(format!("{name}="));
            option.push(value);
            ["-o".into(), option]
        };
        if reuse == Reuse::Fresh {
            let none = [
                option("ControlMaster", "no".into()),
                option("ControlPath", "none".into()),
            ];
            return Ok(none.concat());
        }
        if self.shares_already()? {
            return Ok(Vec::new());
        }
        let folder = sockets()?;
        let options = [
            option("ControlMaster", "auto".into()),
            option("ControlPath", folder.join("%C").into()),
            option("ControlPersist", KEEP_SECONDS.to_string().into()),
        ];
        Ok(options.concat())
    }

    fn shares_already(&self) -> Result<bool, Error> {
        let mut ssh = Command::new("ssh");
        ssh.args(["-G", "--"]).arg(&self.destination);
        let output = ssh.stdin(Stdio::null()).output().map_err(cannot_start)?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            let message = format!("ssh refuses its settings: {}", printable(said.trim()));
            return Err(Error::new(ErrorCode::Login, message));
        }
        let settings = String::from_utf8_lossy(&output.stdout);
        let path = settings
            .lines()
            .find_map(|line| line.strip_prefix("controlpath "));
        Ok(path.is_some_and(|path| path != "none"))
    }
}

fn cannot_start(error: io::Error) -> Error {
    let message = match error.kind() {
        io::ErrorKind::NotFound => "arc needs ssh, which is not on PATH".to_owned(),
        _ => format!("cannot start ssh: {error}"),
    };
    Error::io(message)
}

/// The path of a socket has to be short, about 100 bytes on a Mac, so this is
/// not below the home directory.
fn sockets() -> Result<PathBuf, Error> {
    let folder = PathBuf::from(format!("/tmp/arc-{}", files::user()));
    files::private_folder(&folder)?;
    Ok(folder)
}

/// Keeps the end of what `ssh` and the login shell print.
fn listen(mut from: impl Read, said: &Mutex<Vec<u8>>) {
    let mut piece = [0; 1024];
    while let Ok(count @ 1..) = from.read(&mut piece) {
        let mut said = said.lock().unwrap_or_else(PoisonError::into_inner);
        said.extend(&piece[..count]);
        let extra = said.len().saturating_sub(MAX_SAID);
        said.drain(..extra);
    }
}

/// A program on another machine.
pub struct Stream {
    pub to: Option<ChildStdin>,
    pub from: Option<ChildStdout>,
    pub process: Process,
}

/// The `ssh` that carries it. The connection ends with this value.
pub struct Process {
    child: Child,
    said: Arc<Mutex<Vec<u8>>>,
    listener: Option<JoinHandle<()>>,
    destination: String,
}

/// How a program on another machine has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    pub code: Option<i32>,
    pub said: String,
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Process {
    /// Waits until it has ended, and ends it if that takes too long.
    pub fn end(&mut self, limit: Duration) -> End {
        let start = Instant::now();
        let code = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break status.code(),
                Ok(None) if start.elapsed() < limit => thread::sleep(Duration::from_millis(2)),
                _ => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break None;
                }
            }
        };
        // The connection that stays behind can still hold this stream.
        if let Some(listener) = self.listener.take() {
            let start = Instant::now();
            while !listener.is_finished() && start.elapsed() < Duration::from_millis(100) {
                thread::sleep(Duration::from_millis(1));
            }
        }
        let said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        let said = printable(&String::from_utf8_lossy(&said));
        End {
            code,
            said: said.trim().to_owned(),
        }
    }

    /// Why there is no connection. `None` if `ssh` has done its part, and the
    /// program there has ended.
    pub fn failure(&self, end: &End) -> Option<Error> {
        match end.code {
            Some(FAILED) => Some(explain(&self.destination, &end.said)),
            Some(_) => None,
            None => {
                let message = "no answer in time";
                Some(Error::new(ErrorCode::Unreachable, message))
            }
        }
    }
}

/// What to do about an `ssh` that has failed.
fn explain(destination: &str, said: &str) -> Error {
    // The last line has the reason, and those before may be a banner.
    let last = said.lines().rev().find(|line| !line.trim().is_empty());
    let last = last.unwrap_or("ssh has ended without a reason").trim();
    let by_hand = ash::text::command_line(&["ssh", destination]);
    let login = |problem: &str| {
        let message = format!("{problem}\nto log in once by hand, which shows more: {by_hand}");
        Error::new(ErrorCode::Login, message)
    };
    if said.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        return login(
            "the machine has another host key than the one that ssh knows; find out why before \
             you trust it",
        );
    }
    if said.contains("Host key verification failed") {
        return login("ssh does not know the host key of this machine yet, and arc accepts none");
    }
    if said.contains("Permission denied") || said.contains("Too many authentication failures") {
        return login(&format!(
            "ssh cannot log in without asking for something: {last}"
        ));
    }
    let known = [
        ("Connection refused", "connection refused"),
        ("timed out", "connection timed out"),
        (
            "Could not resolve hostname",
            "the name of the host is not known",
        ),
        ("No route to host", "no route to the host"),
        ("Network is unreachable", "the network is unreachable"),
    ];
    let reason = known.iter().find(|(sign, _)| said.contains(sign));
    let reason = reason.map_or(last, |(_, reason)| reason);
    Error::new(ErrorCode::Unreachable, reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_destination_is_never_an_option() {
        for given in ["", "-oProxyCommand=x", "a b", "a\nb"] {
            assert!(Ssh::new(given).is_err(), "{given:?}");
        }
        for given in ["build@10.0.0.7", "gpu-01", "ssh://a@b:22"] {
            assert!(Ssh::new(given).is_ok(), "{given:?}");
        }
    }

    #[test]
    fn a_failure_says_what_to_do() {
        let code = |said: &str| explain("a@b", said).code;
        let changed = "@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @\nHost key \
                       verification failed.";
        assert_eq!(code(changed), ErrorCode::Login);
        let denied = explain("a@b", "Hello\na@b: Permission denied (publickey).");
        assert_eq!(denied.code, ErrorCode::Login);
        assert!(denied.message.contains("(publickey)"), "{denied}");
        assert!(denied.message.ends_with("ssh a@b"), "{denied}");
        let refused = explain("a", "ssh: connect to host a port 22: Connection refused");
        assert_eq!(refused.code, ErrorCode::Unreachable);
        assert_eq!(refused.message, "connection refused");
        assert_eq!(explain("a", "odd").message, "odd");
    }
}
