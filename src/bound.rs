//! Names of directories on this machine, as in `@web/src`.
//!
//! `ash bind` gives them, for one session of `ash`, which is asked for them as
//! `ard` and `aed` do. A name that nobody knows is a mistake and never a usual
//! path: a push would take a directory that is called `@web` by chance, and a pull
//! would make one.

use std::collections::BTreeMap;
use std::env;
use std::path::{Component, Path, PathBuf, is_separator};
use std::process::{Command, Stdio};

use ash::session::is_name;
use ash::text::{Text, command_line};
use serde::Deserialize;

use crate::caller;
use crate::model::{Error, ErrorCode};

/// Stands for every directory in `ash`.
const ALL: &str = "all";

/// A path without a name.
#[derive(Debug, PartialEq, Eq)]
pub struct Local {
    pub path: PathBuf,
    /// What is worth knowing about its name.
    pub note: Option<String>,
}

/// Puts the directory in the place of its name. `session` is that of `--session`.
pub fn local(given: &Path, session: Option<&str>) -> Result<Local, Error> {
    let mut parts = given.components();
    let first = match parts.next() {
        Some(Component::Normal(first)) => first.to_str(),
        _ => None,
    };
    let Some((first, name)) = first.and_then(|first| Some((first, first.strip_prefix('@')?)))
    else {
        return Ok(Local {
            path: given.to_owned(),
            note: None,
        });
    };
    let is_here = Path::new(first).symlink_metadata().is_ok();
    let literal = format!("./{}", given.display());
    if !is_name(name) || name == ALL {
        if is_here {
            return Ok(Local {
                path: given.to_owned(),
                note: None,
            });
        }
        return Err(Error::usage(format!(
            "there is no '{first}' here, and 'ash bind' gives no such name: one has lowercase \
             letters, digits, '-' and '_', at least one letter, and is not '{ALL}'\nif it is a \
             path: {literal}"
        )));
    }
    let (dir, note) = directory(name, session).map_err(|error| match error.code {
        ErrorCode::NotFound => {
            let message = format!("{error}\nif '{first}' is no name but a path: {literal}");
            Error::new(error.code, message)
        }
        _ => error,
    })?;
    if is_here {
        return Err(Error::usage(format!(
            "'{first}' is the name of {}, and there is something called that here, too\nfor the \
             latter: {literal}",
            dir.display()
        )));
    }
    if !dir.is_absolute() || !dir.is_dir() {
        let message = format!("'{first}' is the name of {}, which is gone", dir.display());
        return Err(Error::new(ErrorCode::Directory, message));
    }
    let mut path = dir;
    path.extend(parts);
    // `arc pull` puts a file into what ends like that.
    let last = given.as_os_str().as_encoded_bytes().last();
    if last.is_some_and(|byte| is_separator(char::from(*byte))) {
        path.push("");
    }
    Ok(Local { path, note })
}

/// What a name stands for, and what to say about that.
///
/// `ash` finds its session without `--session` and `ARC_SESSION`, which are for `arc`
/// alone. With one of these, its names are in the session that they name, and those
/// that `ash @web` would use here may be others.
fn directory(name: &str, session: Option<&str>) -> Result<(PathBuf, Option<String>), Error> {
    if !is_installed() {
        let message = format!(
            "'@{name}' is a name of 'ash bind', and there is no ash on the PATH, or one before \
             0.6.0"
        );
        return Err(Error::new(ErrorCode::NotFound, message));
    }
    let here = Known::ask(None)?;
    let own = caller::own(session, |name| env::var_os(name))?;
    let Some((id, source)) = own.filter(|(id, _)| *id != here.session) else {
        let dir = here.names.get(name).cloned();
        return Ok((dir.ok_or_else(|| here.unknown(name, None))?, None));
    };
    let own = Known::ask(Some(&id))?;
    let other = &here.session;
    match (own.names.get(name), here.names.get(name)) {
        (Some(dir), Some(there)) if dir != there => {
            let (dir_shown, there) = (dir.display(), there.display());
            if source != "--session" {
                return Err(Error::usage(format!(
                    "'@{name}' is {dir_shown} in session {id}, which {source} names, and {there} \
                     in session {other}, which ash uses here\nto choose one: --session {id} or \
                     --session {other}"
                )));
            }
            let note = format!(
                "@{name} is {dir_shown} in session {id}; ash uses session {other} here, where it \
                 is {there}"
            );
            Ok((dir.clone(), Some(note)))
        }
        (Some(dir), _) => Ok((dir.clone(), None)),
        (None, Some(there)) => {
            let bind = bind(name, &there.to_string_lossy(), Some(&id));
            let message = format!(
                "no directory has the name '{name}' in session {id}, which {source} names{}\nash \
                 uses session {other} here, where it is {}\nto use that one: --session \
                 {other}\nto give it the name in session {id}, too: {bind}",
                own.others(),
                there.display()
            );
            Err(Error::new(ErrorCode::NotFound, message))
        }
        (None, None) => Err(own.unknown(name, Some(&here))),
    }
}

/// Some systems have a shell called `ash`. It would take `status` for a script, but
/// does not know this option.
fn is_installed() -> bool {
    let output = Command::new("ash")
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let said = output.map(|output| output.stdout).unwrap_or_default();
    let version = said.strip_prefix(b"ash ");
    version.is_some_and(|version| version.first().is_some_and(u8::is_ascii_digit))
}

/// The command that gives a directory a name.
fn bind(name: &str, dir: &str, session: Option<&str>) -> String {
    let session = session.map(|id| format!("--session={id}"));
    let words = ["ash", "bind", name, dir].map(str::to_owned);
    command_line(&words.into_iter().chain(session).collect::<Vec<_>>())
}

/// What `ash` knows in a session.
struct Known {
    session: String,
    /// Whether it was asked for this very session.
    is_given: bool,
    names: BTreeMap<String, PathBuf>,
    /// Those that were forgotten when the session has expired.
    lost: BTreeMap<String, Text>,
}

impl Known {
    fn ask(session: Option<&str>) -> Result<Self, Error> {
        let option = session.map(|id| format!("--session={id}"));
        let output = Command::new("ash")
            .args(["status", "--json"])
            .args(&option)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let failed = |why: String| {
            let message = format!("ash cannot say which names there are: {why}");
            Error::new(ErrorCode::State, message)
        };
        let output = output.map_err(|error| failed(error.to_string()))?;
        Self::read(&output.stdout, session.is_some()).map_err(failed)
    }

    fn read(answer: &[u8], is_given: bool) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Answer {
            data: Option<Data>,
            error: Option<Problem>,
        }
        #[derive(Deserialize)]
        struct Data {
            session: String,
            slots: Vec<Slot>,
            #[serde(default)]
            expired: Option<Expired>,
        }
        #[derive(Deserialize)]
        struct Slot {
            name: String,
            dir: PathBuf,
        }
        #[derive(Deserialize)]
        struct Expired {
            #[serde(default)]
            slots: BTreeMap<String, Text>,
        }
        #[derive(Deserialize)]
        struct Problem {
            message: String,
        }
        let odd = |why: &str| format!("arc does not understand its answer ({why})");
        let answer: Answer =
            serde_json::from_slice(answer).map_err(|error| odd(&error.to_string()))?;
        if let Some(problem) = answer.error {
            return Err(problem.message);
        }
        let data = answer.data.ok_or_else(|| odd("it is empty"))?;
        let slots = data.slots.into_iter();
        Ok(Self {
            session: data.session,
            is_given,
            names: slots.map(|slot| (slot.name, slot.dir)).collect(),
            lost: data.expired.map(|it| it.slots).unwrap_or_default(),
        })
    }

    /// `; there is @api, @lib`
    fn others(&self) -> String {
        let names: Vec<String> = self.names.keys().map(|name| format!("@{name}")).collect();
        match names.is_empty() {
            true => "; there is none".to_owned(),
            false => format!("; there is {}", names.join(", ")),
        }
    }

    /// `here` is what `ash` uses without `--session`, if that is another one.
    fn unknown(&self, name: &str, here: Option<&Self>) -> Error {
        let id = &self.session;
        let given = self.is_given.then_some(&**id);
        let mut message = match self.lost.get(name) {
            Some(dir) => format!(
                "session {id} of ash has expired, and with it the name '{name}'\nto give it \
                 again: {}",
                bind(name, &dir.shown(), given)
            ),
            None => format!(
                "no directory has the name '{name}' in session {id} of ash{}\nto give it to one: \
                 {}",
                self.others(),
                bind(name, "DIR", given)
            ),
        };
        if let Some(here) = here {
            message += &format!(
                "\nash uses session {} here, which does not have it either{}",
                here.session,
                here.others()
            );
        }
        Error::new(ErrorCode::NotFound, message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_usual_path_stays_as_it_is() {
        // Nobody is asked about these.
        for path in [
            ".", "-", "", "a/@web", "./@web/a", "../@web", "/@web", "a@web", "~/@web",
        ] {
            let found = local(Path::new(path), None).unwrap();
            assert_eq!(found.path, Path::new(path));
            assert_eq!(found.note, None);
        }
        for path in ["@", "@Web/a", "@12", "@all/a", "@-web", "@a.rs", "@web:a"] {
            let error = local(Path::new(path), None).unwrap_err();
            assert_eq!(error.code, ErrorCode::Usage, "{path}");
            assert!(error.message.ends_with(&format!(": ./{path}")), "{error}");
        }
    }

    #[test]
    fn an_answer_of_ash_is_read() {
        let answer = r#"{"schema":1,"ok":true,"command":"status","data":{"session":"x","cwd":null,
            "slots":[{"name":"web","dir":"/w","env":["PORT"],"env_files":[]}],
            "expired":{"cwd":null,"env":[],"slots":{"api":"/a"},"stopped":[],"ttl_ms":1}},
            "truncated":false,"next":null,"error":null}"#;
        let known = Known::read(answer.as_bytes(), false).unwrap();
        assert_eq!(known.session, "x");
        assert_eq!(known.names["web"], Path::new("/w"));
        assert_eq!(known.lost["api"].shown(), "/a");
        let error = r#"{"data":null,"error":{"code":"session","message":"it is damaged"}}"#;
        let failed = |answer: &str| Known::read(answer.as_bytes(), false).err().unwrap();
        assert_eq!(failed(error), "it is damaged");
        for odd in ["", "x", "{}", r#"{"data":{"session":"x"}}"#] {
            assert!(failed(odd).contains("does not understand"), "{odd}");
        }
    }
}
