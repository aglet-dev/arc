//! Runners on the machine that they run on: how a new one takes its place, and
//! when an old one goes.

use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::files::{self, RUNNERS};
use crate::model::VERSION;

/// The hidden command that a new runner is started with to take its place.
pub const INSTALL: &str = "__install";
/// Its answer, so that nothing else is taken for one.
pub const INSTALLED: &str = "arc: installed";
/// What it is called in its folder.
const PROGRAM: &str = if cfg!(windows) { "arc.exe" } else { "arc" };
/// Runners of other builds go after so much time without use.
const KEPT: Duration = Duration::from_secs(7 * 24 * 3600);
/// Its time is that of the last use.
const USED: &str = "used";
/// How the names of programs start that had to make room while they ran.
#[cfg(windows)]
const ASIDE: &str = "old-";
/// Begins the name of a program for Windows that has just been sent there.
pub const NEW: &str = "new-";

/// Runs on the other machine, as the file that has just arrived.
pub fn install_self(sum: Option<&str>) -> Result<(), String> {
    let path = std::env::current_exe().map_err(|error| error.to_string())?;
    let content = fs::read(&path).map_err(|error| error.to_string())?;
    if sum != Some(blake3::hash(&content).to_hex().as_str()) {
        return Err("the file has not arrived as it was sent".to_owned());
    }
    let folder = path.parent().ok_or("it is in no folder")?;
    let runner = folder.join(PROGRAM);
    // Another call may have been faster, and may run it already.
    if fs::read(&runner).ok().as_ref() != Some(&content) {
        put(&path, &runner).map_err(|error| error.to_string())?;
    }
    touch(folder);
    println!("{INSTALLED}");
    Ok(())
}

#[cfg(unix)]
fn put(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

/// Nothing can replace a program that runs, but it can get another name.
#[cfg(windows)]
fn put(from: &Path, to: &Path) -> io::Result<()> {
    let Err(error) = fs::rename(from, to) else {
        return Ok(());
    };
    let aside = to.with_file_name(format!("{ASIDE}{}.exe", files::unique()));
    if fs::rename(to, &aside).is_err() {
        return Err(error);
    }
    files::rename(from, to).inspect_err(|_| drop(fs::rename(&aside, to)))
}

// ----- Runners of other builds -----

/// Takes note that this runner is in use.
pub fn note_use() {
    let path = std::env::current_exe().ok();
    if let Some(folder) = path.as_deref().and_then(Path::parent)
        && is_runner(folder)
    {
        touch(folder);
    }
}

fn touch(folder: &Path) {
    let file = File::create(folder.join(USED));
    let _ = file.and_then(|file| file.set_modified(SystemTime::now()));
}

fn is_runner(folder: &Path) -> bool {
    let all = files::home().map(|home| home.join(RUNNERS));
    all.is_ok_and(|all| folder.parent() == Some(&all))
}

/// Deletes the runners that nobody has used for a week, but none that a job
/// still needs.
pub fn delete_old(is_needed: impl Fn(&str) -> bool) {
    // Nobody here knows what runs on the other machine.
    if files::is_shared() {
        return;
    }
    let Ok(all) = files::home().map(|home| home.join(RUNNERS)) else {
        return;
    };
    for entry in fs::read_dir(all).into_iter().flatten().flatten() {
        let folder = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        #[cfg(windows)]
        delete_aside(&folder);
        let is_old = files::age(&folder.join(USED)).is_some_and(|age| age > KEPT);
        if is_old && name != VERSION && !is_needed(&name) {
            let _ = fs::remove_dir_all(&folder);
        }
    }
}

/// Those that still run stay.
#[cfg(windows)]
fn delete_aside(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // What came with a connection that broke off
        let is_left = name.starts_with(NEW)
            && files::age(&entry.path()).is_some_and(|age| age > Duration::from_secs(3600));
        if name.starts_with(ASIDE) || is_left {
            let _ = fs::remove_file(entry.path());
        }
    }
}
