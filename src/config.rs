//! The nodes that this machine knows, in `~/.config/arc/nodes.toml`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use ard::similar;
use serde::{Deserialize, Serialize};

use crate::deploy::Platform;
use crate::files;
use crate::model::{Error, ErrorCode};
use crate::transport::Ssh;

const FILE: &str = "nodes.toml";
const HEAD: &str = "# Written by `arc node`. Comments are lost with the next change.\n\n";

/// Another machine, and how to run something on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// What `ssh` is given.
    pub ssh: String,
    /// On that machine, and where relative paths count from. That is the home
    /// directory if there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    /// As in `x86_64-unknown-linux-musl`.
    pub platform: Platform,
    /// Without those that every node has by itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

impl Node {
    pub fn all_tags(&self) -> Vec<String> {
        let own = self.platform.tags().map(str::to_owned);
        let mut tags = own.to_vec();
        for tag in &self.tags {
            if !tags.contains(tag) {
                tags.push(tag.clone());
            }
        }
        tags
    }

    pub fn ssh(&self) -> Result<Ssh, Error> {
        let ssh = Ssh::new(&self.ssh)?;
        Ok(Ssh {
            is_windows: self.platform.is_windows(),
            ..ssh
        })
    }

    pub fn workdir(&self) -> &str {
        self.workdir.as_deref().unwrap_or("~")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Nodes {
    #[serde(default)]
    pub nodes: BTreeMap<String, Node>,
}

impl Nodes {
    fn path() -> Result<PathBuf, Error> {
        Ok(files::config()?.join(FILE))
    }

    pub fn load() -> Result<Self, Error> {
        Self::read(&Self::path()?)
    }

    fn read(path: &Path) -> Result<Self, Error> {
        let failed = |error: &dyn std::fmt::Display| {
            let message = format!("cannot use {}: {error}", path.display());
            Error::new(ErrorCode::Config, message)
        };
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(failed(&error)),
        };
        // Whoever can change it decides where commands run, and it can have
        // secrets.
        let metadata = path.metadata().map_err(|error| failed(&error))?;
        if metadata.uid() != files::user() {
            return Err(failed(&"it belongs to another user"));
        }
        if metadata.mode() & 0o077 != 0 {
            let private = fs::Permissions::from_mode(0o600);
            fs::set_permissions(path, private).map_err(|error| failed(&error))?;
        }
        let nodes: Self = toml::from_str(&text).map_err(|error| {
            // The whole error would show the line, which can have a secret.
            let line = error.span().map_or(1, |span| {
                text[..span.start.min(text.len())].matches('\n').count() + 1
            });
            failed(&format!("line {line}: {}", error.message()))
        })?;
        for (name, node) in &nodes.nodes {
            check_name(name).map_err(|problem| failed(&problem))?;
            node.ssh().map_err(|error| failed(&error))?;
        }
        Ok(nodes)
    }

    /// Changes the file while no other call can.
    pub fn update<T>(change: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        let path = Self::path()?;
        let _lock = files::lock(&path.with_extension("lock"), true)?;
        let mut nodes = Self::read(&path)?;
        let result = change(&mut nodes)?;
        nodes.write(&path)?;
        Ok(result)
    }

    fn write(&self, path: &Path) -> Result<(), Error> {
        let failed = |error: &dyn std::fmt::Display| {
            let message = format!("cannot write {}: {error}", path.display());
            Error::new(ErrorCode::Config, message)
        };
        let text = toml::to_string(self).map_err(|error| failed(&error))?;
        let written = files::replace(path, (HEAD.to_owned() + &text).as_bytes());
        written.map_err(|error| failed(&error))
    }

    pub fn find(&self, name: &str) -> Result<&Node, Error> {
        if let Some(node) = self.nodes.get(name) {
            return Ok(node);
        }
        let names: Vec<&str> = self.nodes.keys().map(String::as_str).collect();
        let hint = match (similar::closest(name, names.iter().copied()), names.len()) {
            (_, 0) => "\nto add one: arc node add NAME USER@HOST".to_owned(),
            (Some(close), _) => format!("; did you mean '{close}'?"),
            (None, _) => format!("; there is {}", names.join(", ")),
        };
        let message = format!("no node is called '{name}'{hint}");
        Err(Error::new(ErrorCode::Node, message))
    }

    /// The nodes for a command, each of them once: in the order in which they are
    /// named, and otherwise by their names. There is at least one, or an error.
    pub fn choose(&self, choice: &Choice) -> Result<Vec<(String, Node)>, Error> {
        let refused = |message: String| Err(Error::new(ErrorCode::Node, message));
        let named = |(name, node): (&String, &Node)| (name.clone(), node.clone());
        if self.nodes.is_empty() {
            let message = "there are no nodes yet; to add one: arc node add NAME USER@HOST";
            return refused(message.to_owned());
        }
        match choice {
            Choice::Names(names) => {
                // All that is wrong, so that nobody has to try again for each.
                let unknown = names.iter().filter_map(|name| self.find(name).err());
                let mut unknown: Vec<String> = unknown.map(|error| error.message).collect();
                unknown.dedup();
                if !unknown.is_empty() {
                    return refused(unknown.join("\n"));
                }
                let mut chosen: Vec<(String, Node)> = Vec::new();
                for name in names {
                    if chosen.iter().all(|(other, _)| other != name) {
                        chosen.push((name.clone(), self.find(name)?.clone()));
                    }
                }
                Ok(chosen)
            }
            Choice::Tags(tags) => {
                let known: BTreeSet<String> =
                    self.nodes.values().flat_map(Node::all_tags).collect();
                if let Some(tag) = tags.iter().find(|tag| !known.contains(*tag)) {
                    let known: Vec<&str> = known.iter().map(String::as_str).collect();
                    let hint = match similar::closest(tag, known.iter().copied()) {
                        Some(close) => format!("did you mean '{close}'?"),
                        None => format!("there is {}", known.join(", ")),
                    };
                    return refused(format!("no node has the tag '{tag}'; {hint}"));
                }
                let has_all = |(_, node): &(&String, &Node)| {
                    let own = node.all_tags();
                    tags.iter().all(|tag| own.contains(tag))
                };
                let chosen: Vec<_> = self.nodes.iter().filter(has_all).map(named).collect();
                match chosen.is_empty() {
                    true => refused(format!("no node has all of the tags {}", tags.join(", "))),
                    false => Ok(chosen),
                }
            }
            Choice::All => Ok(self.nodes.iter().map(named).collect()),
        }
    }
}

/// How a call names the nodes that it is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Names(Vec<String>),
    /// Those that have all of these.
    Tags(Vec<String>),
    All,
}

/// The same as for a job, so that it is never taken for a number.
pub fn check_name(name: &str) -> Result<(), String> {
    match ash::session::is_name(name) {
        true => Ok(()),
        false => Err(format!(
            "'{name}' is no name for a node: it has lowercase letters, digits, '-' and '_', and at \
             least one letter"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(text: &str) -> (PathBuf, PathBuf) {
        let folder = std::env::temp_dir().join(format!("arc-config-{}", files::unique()));
        fs::create_dir(&folder).unwrap();
        let path = folder.join(FILE);
        fs::write(&path, text).unwrap();
        (folder, path)
    }

    const TEXT: &str = "[nodes.linux]\nssh = \"build@10.0.0.7\"\nplatform = \
                        \"x86_64-unknown-linux-musl\"\n";

    #[test]
    fn a_node_survives_the_file() {
        let (folder, path) = file(TEXT);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let mut nodes = Nodes::read(&path).unwrap();
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
        let node = nodes.nodes.get_mut("linux").unwrap();
        assert_eq!(node.all_tags(), ["linux", "x86_64"]);
        assert_eq!(node.workdir(), "~");
        node.tags = vec!["linux".to_owned(), "gpu".to_owned()];
        node.env.insert("A".to_owned(), "\"x\"\n".to_owned());
        assert_eq!(node.all_tags(), ["linux", "x86_64", "gpu"]);
        nodes.write(&path).unwrap();
        assert_eq!(Nodes::read(&path).unwrap(), nodes);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn nodes_are_chosen_by_name_or_by_tag() {
        let nodes: Nodes = toml::from_str(
            &[("mac", "aarch64-apple-darwin", "own"), ("arm", LINUX_ARM, "gpu"), ("big", LINUX, "gpu")]
                .map(|(name, platform, tag)| {
                    format!("[nodes.{name}]\nssh = \"{name}\"\nplatform = \"{platform}\"\ntags = [\"{tag}\"]\n")
                })
                .concat(),
        )
        .unwrap();
        let of = |choice| {
            let chosen = nodes.choose(&choice)?;
            Ok::<_, Error>(chosen.into_iter().map(|(name, _)| name).collect::<Vec<_>>())
        };
        let words = |words: &[&str]| {
            words
                .iter()
                .map(|word| (*word).to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            of(Choice::Names(words(&["mac", "arm", "mac"]))).unwrap(),
            ["mac", "arm"]
        );
        assert_eq!(of(Choice::All).unwrap(), ["arm", "big", "mac"]);
        assert_eq!(of(Choice::Tags(words(&["linux"]))).unwrap(), ["arm", "big"]);
        assert_eq!(
            of(Choice::Tags(words(&["gpu", "x86_64"]))).unwrap(),
            ["big"]
        );
        let error = |choice| of(choice).unwrap_err().message;
        let names = error(Choice::Names(words(&["mac", "amr", "none"])));
        assert_eq!(names.lines().count(), 2, "{names}");
        assert!(error(Choice::Tags(words(&["gpus"]))).contains("did you mean 'gpu'?"));
        let none = error(Choice::Tags(words(&["own", "linux"])));
        assert_eq!(none, "no node has all of the tags own, linux");
        assert!(Nodes::default().choose(&Choice::All).is_err());
    }

    const LINUX: &str = "x86_64-unknown-linux-musl";
    const LINUX_ARM: &str = "aarch64-unknown-linux-musl";

    #[test]
    fn a_damaged_file_is_not_shown() {
        for text in [
            format!("{TEXT}env = {{ TOKEN = \"hunter2\" }}\nodd = 1\n"),
            format!("{TEXT}env = {{ TOKEN = hunter2 }}\n"),
            TEXT.replace("linux]", "Linux]"),
            TEXT.replace("build@", "-o"),
        ] {
            let (folder, path) = file(&text);
            let error = Nodes::read(&path).unwrap_err();
            assert_eq!(error.code, ErrorCode::Config);
            assert!(!error.message.contains("hunter2"), "{error}");
            fs::remove_dir_all(&folder).unwrap();
        }
    }
}
