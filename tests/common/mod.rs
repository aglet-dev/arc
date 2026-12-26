//! Runs `arc` against an `sshd` of its own on this machine. Each side has a home
//! directory of its own, and the way between them can be cut.
#![allow(dead_code)]

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use arc::model::VERSION;
use serde_json::Value;

pub struct Bench {
    pub root: PathBuf,
    /// The home directories of the two sides.
    pub near: PathBuf,
    pub far: PathBuf,
    pub gate: Gate,
    daemon: Child,
}

/// How the other side is set up.
#[derive(Default)]
pub struct Setup<'a> {
    /// Lines for `sshd_config`.
    pub daemon: &'a str,
    /// Lines for `~/.ssh/config`.
    pub client: &'a str,
    /// Without the runner of this build, which has to be installed then.
    pub is_bare: bool,
}

#[derive(Debug)]
pub struct Output {
    pub exit: i32,
    pub out: String,
    pub error: String,
    pub took: Duration,
}

impl Output {
    #[track_caller]
    pub fn json(&self) -> Value {
        let mut lines = self.out.lines();
        let line = lines.next().unwrap_or_else(|| panic!("{self:?}"));
        let json = serde_json::from_str(line).unwrap_or_else(|_| panic!("{self:?}"));
        assert_eq!(lines.next(), None, "{}", self.out);
        json
    }

    #[track_caller]
    pub fn ok(self) -> Self {
        assert_eq!(self.exit, 0, "{self:?}");
        self
    }

    #[track_caller]
    pub fn failed(self, exit: i32) -> Self {
        assert_eq!(self.exit, exit, "{self:?}");
        self
    }

    #[track_caller]
    pub fn says(self, text: &str) -> Self {
        let all = self.out.clone() + &self.error;
        assert!(all.contains(text), "no '{text}' in {self:#?}");
        self
    }

    #[track_caller]
    pub fn never_says(self, text: &str) -> Self {
        let all = self.out.clone() + &self.error;
        assert!(!all.contains(text), "'{text}' in {self:#?}");
        self
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn run(program: &str, args: &[&str]) {
    let output = Command::new(program).args(args).output().unwrap();
    assert!(output.status.success(), "{program} {args:?}: {output:?}");
}

/// Copies nothing: the program for the tests is large.
fn link(from: &Path, to: &Path) {
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    if fs::hard_link(from, to).is_err() {
        fs::copy(from, to).unwrap();
    }
}

/// Starts an `sshd`. Until it listens, its port is free, so that another test can
/// take it. Then it ends, and gets another one.
fn serve(root: &Path, far: &Path, settings: &str) -> (u16, Child) {
    let path = |name: &str| root.join(name).to_str().unwrap().to_owned();
    let log = || fs::read_to_string(root.join("sshd.log")).unwrap();
    // Only root needs it.
    let _ = fs::create_dir_all("/run/sshd");
    for _ in 0..10 {
        let port = free_port();
        // The first value counts, so those of a test come first.
        let config = format!(
            "{}\nPort {port}\nListenAddress 127.0.0.1\nHostKey {}\nAuthorizedKeysFile {}\n\
             PidFile none\nUsePAM no\nStrictModes no\nPasswordAuthentication no\n\
             KbdInteractiveAuthentication no\nMaxStartups 100\nMaxSessions 100\nSetEnv HOME={}\n",
            settings.replace("@FAR@", far.to_str().unwrap()),
            path("host"),
            path("authorized"),
            far.display(),
        );
        fs::write(root.join("sshd_config"), config).unwrap();
        let mut daemon = Command::new("/usr/sbin/sshd")
            .args(["-D", "-e", "-f", &path("sshd_config")])
            .stdin(Stdio::null())
            .stderr(fs::File::create(root.join("sshd.log")).unwrap())
            .spawn()
            .unwrap();
        let start = Instant::now();
        while daemon.try_wait().unwrap().is_none() {
            if log().contains("Server listening on") {
                return (port, daemon);
            }
            assert!(start.elapsed().as_secs() < 10, "{}", log());
            thread::sleep(Duration::from_millis(5));
        }
    }
    panic!("no sshd starts: {}", log());
}

impl Bench {
    /// With a node that is called `box`.
    pub fn new() -> Self {
        Self::with(Setup::default())
    }

    pub fn with(setup: Setup) -> Self {
        let bench = Self::without_node(setup);
        let nodes = format!(
            "[nodes.box]\nssh = \"box\"\nplatform = \"{}\"\n",
            arc::deploy::Platform::own().unwrap().target()
        );
        let folder = bench.near.join(".config/arc");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("nodes.toml"), nodes).unwrap();
        bench
    }

    pub fn without_node(setup: Setup) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::SeqCst);
        let root = env::temp_dir().join(format!("arc-test-{}-{count}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let (near, far) = (root.join("near"), root.join("far"));
        for folder in [&near.join("bin"), &far] {
            fs::create_dir_all(folder).unwrap();
        }
        let path = |name: &str| root.join(name).to_str().unwrap().to_owned();
        for key in ["host", "user"] {
            run(
                "ssh-keygen",
                &["-q", "-t", "ed25519", "-N", "", "-f", &path(key)],
            );
        }
        fs::copy(root.join("user.pub"), root.join("authorized")).unwrap();
        // Only root needs it.
        let _ = fs::create_dir_all("/run/sshd");
        let (port, daemon) = serve(&root, &far, setup.daemon);
        let gate = Gate::new(port);

        let host = fs::read_to_string(root.join("host.pub")).unwrap();
        fs::write(root.join("known"), format!("box {host}")).unwrap();
        let config = format!(
            "{}\nHost box gpu-01\nHostName 127.0.0.1\nHostKeyAlias box\nPort {}\nIdentityFile {}\n\
             IdentitiesOnly yes\nUserKnownHostsFile {}\nGlobalKnownHostsFile /dev/null\n",
            setup.client,
            gate.port,
            path("user"),
            path("known"),
        );
        fs::write(root.join("ssh_config"), config).unwrap();
        // `ssh` looks for its settings where the system says that the home
        // directory is.
        let ssh = find("ssh");
        let wrapper = near.join("bin/ssh");
        let script = format!(
            "#!/bin/sh\nexec {} -F {} \"$@\"\n",
            ssh.display(),
            path("ssh_config")
        );
        fs::write(&wrapper, script).unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();

        let bench = Self {
            root,
            near,
            far,
            gate,
            daemon,
        };
        if !setup.is_bare {
            link(Path::new(env!("CARGO_BIN_EXE_arc")), &bench.runner());
        }
        bench
    }

    /// Where the runner of this build is.
    pub fn runner(&self) -> PathBuf {
        self.far.join(format!(".local/share/arc/{VERSION}/arc"))
    }

    pub fn command<S: AsRef<OsStr>>(&self, args: &[S]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arc"));
        let path = env::var_os("PATH").unwrap_or_default();
        let path = [self.near.join("bin")]
            .into_iter()
            .chain(env::split_paths(&path));
        command
            .args(args)
            .current_dir(&self.near)
            .env("PATH", env::join_paths(path).unwrap())
            .env("HOME", &self.near)
            .env("ARC_SESSION", "test")
            .stdin(Stdio::null());
        for name in ["ASH_SESSION", "CLAUDE_CODE_SESSION_ID", "ASH_RUN"] {
            command.env_remove(name);
        }
        command
    }

    pub fn arc<S: AsRef<OsStr>>(&self, args: &[S]) -> Output {
        finish(self.command(args))
    }

    /// A file on the other side.
    pub fn put(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        put(&self.far, name, text)
    }

    pub fn text(&self, name: &str) -> String {
        fs::read_to_string(self.far.join(name)).unwrap()
    }
}

/// A server for `python3`, which takes the port and what it answers. That of
/// Python itself asks for the name of the machine first, which can take longer
/// than half a minute on a Mac.
pub const SERVER: &str = r#"
import socket, sys
server = socket.create_server(("127.0.0.1", int(sys.argv[1])))
while True:
    client = server.accept()[0]
    try:
        client.recv(9999)
        client.sendall(f"HTTP/1.0 {sys.argv[2]} X\r\n\r\n".encode())
    except OSError:
        pass
    client.close()
"#;

pub fn put(folder: &Path, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
    let path = folder.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    path
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        self.gate.cut();
        if !thread::panicking() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

pub fn finish(mut command: Command) -> Output {
    let start = Instant::now();
    let output = command.output().unwrap();
    Output {
        exit: output.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&output.stdout).into_owned(),
        error: String::from_utf8_lossy(&output.stderr).into_owned(),
        took: start.elapsed(),
    }
}

pub fn find(program: &str) -> PathBuf {
    let path = env::var_os("PATH").unwrap();
    let mut found = env::split_paths(&path).map(|folder| folder.join(program));
    found
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("the tests need {program}"))
}

/// Stands between `ssh` and `sshd`, as the network does.
pub struct Gate {
    pub port: u16,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    connections: Vec<TcpStream>,
    /// Nothing goes through, and nobody is told.
    is_frozen: bool,
    is_closed: bool,
    /// Bytes that went from the other side to this one, and the other way.
    received: u64,
    sent: u64,
}

impl Gate {
    fn new(to: u16) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        thread::spawn(move || {
            for near in listener.incoming() {
                let Ok(near) = near else { return };
                let mut state = shared.lock().unwrap();
                if state.is_closed {
                    continue;
                }
                let Ok(far) = TcpStream::connect(("127.0.0.1", to)) else {
                    continue;
                };
                for (from, to, is_sent) in [(&near, &far, true), (&far, &near, false)] {
                    let _ = from.set_nodelay(true);
                    let from = from.try_clone().unwrap();
                    let to = to.try_clone().unwrap();
                    let shared = Arc::clone(&shared);
                    thread::spawn(move || pass(from, to, is_sent, &shared));
                }
                state.connections.extend([near, far]);
            }
        });
        Self { port, state }
    }

    /// Ends every connection, as if a machine on the way had started anew.
    pub fn cut(&self) {
        let mut state = self.state.lock().unwrap();
        for connection in state.connections.drain(..) {
            let _ = connection.shutdown(Shutdown::Both);
        }
    }

    /// The same, and lets no new one through.
    pub fn close(&self) {
        self.state.lock().unwrap().is_closed = true;
        self.cut();
    }

    /// Drops everything without a word, as if a cable was pulled out.
    pub fn freeze(&self) {
        self.state.lock().unwrap().is_frozen = true;
    }

    /// Lets new connections through. Old ones stay as they are.
    pub fn open(&self) {
        let mut state = self.state.lock().unwrap();
        (state.is_closed, state.is_frozen) = (false, false);
    }

    pub fn received(&self) -> u64 {
        self.state.lock().unwrap().received
    }

    pub fn sent(&self) -> u64 {
        self.state.lock().unwrap().sent
    }
}

fn pass(mut from: TcpStream, mut to: TcpStream, is_sent: bool, state: &Mutex<State>) {
    let mut piece = vec![0; 64 << 10];
    let mut is_dead = false;
    while let Ok(count @ 1..) = from.read(&mut piece) {
        {
            let mut state = state.lock().unwrap();
            // What was lost once does not come back.
            is_dead |= state.is_frozen;
            if is_dead {
                continue;
            }
            match is_sent {
                true => state.sent += count as u64,
                false => state.received += count as u64,
            }
        }
        if to.write_all(&piece[..count]).is_err() {
            break;
        }
    }
    let _ = to.shutdown(Shutdown::Both);
}

/// Waits until something holds.
#[track_caller]
pub fn until(what: &str, mut holds: impl FnMut() -> bool) {
    let start = Instant::now();
    while !holds() {
        assert!(start.elapsed().as_secs() < 20, "never: {what}");
        thread::sleep(Duration::from_millis(10));
    }
}
