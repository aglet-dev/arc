//! What goes through the connection between a client and its runner.
//!
//! Each side first says who it is. The runner puts a mark before that, because a
//! login shell can print something of its own. Then the client sends one request,
//! and the runner answers it. While nothing else is sent, both sides say every
//! few seconds that they are still there, so that each of them notices when the
//! other one is gone, whatever `ssh` does.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Another number means that the two do not understand each other.
pub const PROTOCOL: u32 = 1;
/// Stands before everything that the runner sends.
pub const MARK: &[u8] = b"\n\0arc runner\0\n";
/// What may come before the mark.
const MAX_NOISE: u64 = 4 << 20;
/// Large enough for any command line, and small enough to notice nonsense.
const MAX_FRAME: u32 = 64 << 20;
/// How often each side says that it is there.
const BEAT: Duration = Duration::from_secs(5);
/// Without a word for so long, the other side is taken for gone.
pub const SILENCE: Duration = Duration::from_secs(15);
/// Frames that were read and that nobody has looked at yet.
const WAITING: usize = 16;

const JSON: u8 = 0;
const DATA: u8 = 1;
const ALIVE: u8 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// A message.
    Json(Vec<u8>),
    /// A piece of a file or of a log.
    Data(Vec<u8>),
    Alive,
}

/// The first message of each side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub version: String,
}

impl Hello {
    pub fn own() -> Self {
        Self {
            protocol: PROTOCOL,
            version: crate::model::VERSION.to_owned(),
        }
    }
}

/// Its length, its kind and its content.
fn write_frame(to: &mut (impl Write + ?Sized), kind: u8, content: &[u8]) -> io::Result<()> {
    let length = u32::try_from(content.len()).ok();
    let length = length.filter(|length| *length <= MAX_FRAME);
    let length = length.ok_or_else(|| io::Error::other("the frame is too long"))?;
    let mut head = [0; 5];
    head[..4].copy_from_slice(&length.to_le_bytes());
    head[4] = kind;
    to.write_all(&head)?;
    to.write_all(content)?;
    to.flush()
}

/// The next frame, or `None` if the other side has closed the connection.
fn read_frame(from: &mut impl Read) -> io::Result<Option<Frame>> {
    let mut head = [0; 5];
    let mut filled = 0;
    while filled < head.len() {
        match from.read(&mut head[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    let length = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    if length > MAX_FRAME {
        return Err(io::Error::other("the frame is too long"));
    }
    // Takes no more memory than what has really come.
    let mut content = Vec::new();
    from.take(u64::from(length)).read_to_end(&mut content)?;
    if content.len() != length as usize {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    match head[4] {
        JSON => Ok(Some(Frame::Json(content))),
        DATA => Ok(Some(Frame::Data(content))),
        ALIVE => Ok(Some(Frame::Alive)),
        _ => Err(io::Error::other("the frame has no known kind")),
    }
}

/// Reads until the mark is over. False if the connection has ended before.
pub fn skip_noise(from: &mut impl BufRead) -> io::Result<bool> {
    let mut from = from.take(MAX_NOISE);
    let mut last = Vec::new();
    let end = MARK[MARK.len() - 1];
    loop {
        if from.read_until(end, &mut last)? == 0 {
            return Ok(false);
        }
        if last.ends_with(MARK) {
            return Ok(true);
        }
        // The mark itself has a line break at its beginning.
        let keep = last.len().saturating_sub(MARK.len());
        last.drain(..keep);
    }
}

/// The way to the other side, which several threads can share.
#[derive(Clone)]
pub struct Sender {
    to: Arc<Mutex<dyn Write + Send>>,
}

impl Sender {
    pub fn new(to: impl Write + Send + 'static) -> Self {
        Self {
            to: Arc::new(Mutex::new(to)),
        }
    }

    fn write(&self, kind: u8, content: &[u8]) -> io::Result<()> {
        let mut to = self.to.lock().unwrap_or_else(PoisonError::into_inner);
        write_frame(&mut *to, kind, content)
    }

    pub fn send(&self, message: &impl Serialize) -> io::Result<()> {
        self.write(JSON, &serde_json::to_vec(message)?)
    }

    pub fn data(&self, content: &[u8]) -> io::Result<()> {
        self.write(DATA, content)
    }

    /// Something that stands before the first frame.
    pub fn raw(&self, bytes: &[u8]) -> io::Result<()> {
        let mut to = self.to.lock().unwrap_or_else(PoisonError::into_inner);
        to.write_all(bytes)
    }

    /// Says from now on that this side is there, until the connection is closed.
    pub fn keep_alive(&self) {
        let to = Arc::downgrade(&self.to);
        thread::spawn(move || {
            loop {
                thread::sleep(BEAT);
                let Some(to) = to.upgrade() else { return };
                if (Self { to }).write(ALIVE, &[]).is_err() {
                    return;
                }
            }
        });
    }
}

/// Why nothing more comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    /// The other side has closed the connection, or has stopped to answer.
    Gone,
    /// It has sent something that makes no sense.
    Broken,
    /// The time to wait for it is over.
    Late,
}

/// What the other side sends, read by a thread.
pub struct Receiver {
    frames: mpsc::Receiver<io::Result<Frame>>,
    /// When the last one has come.
    heard: Instant,
}

impl Receiver {
    pub fn new(from: impl Read + Send + 'static) -> Self {
        let (sender, frames) = mpsc::sync_channel(WAITING);
        thread::spawn(move || pass_on(from, &sender));
        Self {
            frames,
            heard: Instant::now(),
        }
    }

    /// The same, but the mark has yet to come, which can take so long.
    pub fn after_mark(from: impl Read + Send + 'static, limit: Duration) -> Self {
        let (sender, frames) = mpsc::sync_channel(WAITING);
        thread::spawn(move || {
            let mut from = BufReader::new(from);
            if let Ok(true) = skip_noise(&mut from) {
                pass_on(from, &sender);
            }
        });
        Self {
            frames,
            heard: Instant::now() + limit,
        }
    }

    /// The next frame that says something, or none after `until`.
    pub fn next(&mut self, until: Option<Instant>) -> Result<Frame, Lost> {
        loop {
            let silent = self.heard + SILENCE;
            let limit = until.map_or(silent, |until| until.min(silent));
            let frame = match self
                .frames
                .recv_timeout(limit.saturating_duration_since(Instant::now()))
            {
                Ok(Ok(frame)) => frame,
                Ok(Err(error)) if error.kind() == io::ErrorKind::Other => {
                    return Err(Lost::Broken);
                }
                Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => return Err(Lost::Gone),
                Err(RecvTimeoutError::Timeout) if limit == silent => return Err(Lost::Gone),
                Err(RecvTimeoutError::Timeout) => return Err(Lost::Late),
            };
            self.heard = Instant::now();
            if frame != Frame::Alive {
                return Ok(frame);
            }
        }
    }

    pub fn message<T: DeserializeOwned>(&mut self, until: Option<Instant>) -> Result<T, Lost> {
        match self.next(until)? {
            Frame::Json(content) => serde_json::from_slice(&content).map_err(|_| Lost::Broken),
            Frame::Data(_) | Frame::Alive => Err(Lost::Broken),
        }
    }

    pub fn data(&mut self) -> Result<Vec<u8>, Lost> {
        match self.next(None)? {
            Frame::Data(content) => Ok(content),
            Frame::Json(_) | Frame::Alive => Err(Lost::Broken),
        }
    }
}

fn pass_on(from: impl Read, to: &SyncSender<io::Result<Frame>>) {
    let mut from = BufReader::with_capacity(64 << 10, from);
    loop {
        let frame = match read_frame(&mut from) {
            Ok(Some(frame)) => Ok(frame),
            Ok(None) => return,
            Err(error) => Err(error),
        };
        let is_over = frame.is_err();
        if to.send(frame).is_err() || is_over {
            return;
        }
    }
}

/// Reads one message without a thread, as at the beginning.
pub fn read_message<T: DeserializeOwned>(from: &mut impl Read) -> io::Result<Option<T>> {
    loop {
        match read_frame(from)? {
            Some(Frame::Json(content)) => return Ok(Some(serde_json::from_slice(&content)?)),
            Some(Frame::Alive) => {}
            Some(Frame::Data(_)) => return Err(io::Error::other("this is no message")),
            None => return Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(frames: &[(u8, &[u8])]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (kind, content) in frames {
            write_frame(&mut bytes, *kind, content).unwrap();
        }
        bytes
    }

    #[test]
    fn frames_follow_each_other() {
        let bytes = bytes(&[(JSON, b"{}"), (ALIVE, b""), (DATA, b"\0\xff")]);
        let mut from = &bytes[..];
        let mut next = || read_frame(&mut from).unwrap();
        assert_eq!(next(), Some(Frame::Json(b"{}".to_vec())));
        assert_eq!(next(), Some(Frame::Alive));
        assert_eq!(next(), Some(Frame::Data(b"\0\xff".to_vec())));
        assert_eq!(next(), None);
        // The other side was killed while it wrote.
        for length in 1..7 {
            assert!(read_frame(&mut &bytes[..length]).is_err(), "{length}");
        }
    }

    #[test]
    fn nonsense_takes_no_memory() {
        assert!(read_frame(&mut &[255; 8][..]).is_err());
        assert!(read_frame(&mut &[0, 0, 0, 0, 9][..]).is_err());
        // It announces much, and sends little.
        assert!(read_frame(&mut &[0, 0, 0, 3, 1, 7][..]).is_err());
    }

    #[test]
    fn what_a_login_shell_prints_is_skipped() {
        let mark = |before: &[u8]| {
            let all = [before, MARK, b"rest"].concat();
            let mut from = &all[..];
            assert!(skip_noise(&mut from).unwrap(), "{before:?}");
            assert_eq!(from, b"rest", "{before:?}");
        };
        mark(b"");
        mark(b"Welcome!\nYou have mail");
        mark(b"\n\0arc runner");
        mark(b"\n\0arc runner\0\t");
        mark(&[b'\n'; 5000]);
        assert!(!skip_noise(&mut &b"bash: no such file\n"[..]).unwrap());
    }

    #[test]
    fn silence_is_noticed_by_its_limit() {
        let (from, _to) = io::pipe().unwrap();
        let mut receiver = Receiver::new(from);
        let until = Instant::now() + Duration::from_millis(20);
        assert_eq!(receiver.next(Some(until)), Err(Lost::Late));
        let mut receiver = Receiver::new(&b""[..]);
        assert_eq!(receiver.next(None), Err(Lost::Gone));
    }
}
