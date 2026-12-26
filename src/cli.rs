//! What `arc` takes on its command line.

use std::path::PathBuf;

use clap::{Command, CommandFactory, Parser};

use arc::config::check_name;

/// Run commands and move files on other machines, for AI agents.
#[derive(Parser)]
#[command(
    name = "arc",
    version = arc::model::VERSION,
    arg_required_else_help = true,
    disable_help_subcommand = true,
    override_usage = "arc COMMAND [OPTIONS]"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Subcommand,

    /// Print the result as one JSON object
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(clap::Subcommand)]
pub enum Subcommand {
    /// Add, remove and list the machines that arc knows
    #[command(
        subcommand,
        override_usage = "arc node add [OPTIONS] NAME SSH_DESTINATION\narc node ls\narc node refresh [OPTIONS] NAME\narc node doctor NAME\narc node rm [OPTIONS] NAME"
    )]
    Node(NodeCommand),
    /// Print the skill of a command, or that of the whole program
    #[command(alias = "help")]
    Skills {
        /// The command [default: the program as a whole]
        command: Option<String>,
    },
    /// What `ssh` starts on a node
    #[command(hide = true)]
    Runner {
        #[arg(long, required = true)]
        stdio: bool,
        /// Whether jobs start in this connection
        #[arg(long)]
        jobs: bool,
    },
}

impl Subcommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Node(_) => "node",
            Self::Skills { .. } => "skills",
            Self::Runner { .. } => "runner",
        }
    }
}

#[derive(clap::Subcommand)]
pub enum NodeCommand {
    /// Check a machine, install the runner there and give it a name
    Add(NodeAddArgs),
    /// Forget a machine
    Rm(NodeRmArgs),
    /// List the machines, without a connection to them
    Ls,
    /// Read the variables of the login shell again, as after a change of PATH
    Refresh(NodeRefreshArgs),
    /// Check everything that a job needs: the login, the runner, the variables, and
    /// whether jobs outlive the connection
    Doctor {
        #[arg(value_name = "NAME", value_parser = parse_node)]
        name: String,
    },
}

#[derive(clap::Args)]
pub struct NodeAddArgs {
    /// Stands for the machine from now on: lowercase letters, digits, `-` and `_`
    #[arg(value_name = "NAME", value_parser = parse_node)]
    pub name: String,

    /// What `ssh` is given: user@host, or a Host of ~/.ssh/config
    #[arg(value_name = "SSH_DESTINATION")]
    pub ssh: String,

    /// Give the machine this tag, can be repeated. Its system and its architecture
    /// are tags by themselves
    #[arg(long = "tag", value_name = "TAG", value_parser = parse_tag)]
    pub tags: Vec<String>,

    /// The directory there that relative paths count from. Put one with ~ into
    /// quotes [default: the home directory]
    #[arg(long, value_name = "DIR")]
    pub workdir: Option<String>,

    /// Set this variable for every command there, can be repeated. The value is
    /// kept in ~/.config/arc/nodes.toml as it is
    #[arg(long = "env", value_name = "KEY=VALUE", value_parser = parse_variable)]
    pub env: Vec<(String, String)>,

    /// Install this program there, instead of the one from the release
    #[arg(long, value_name = "PATH")]
    pub runner_binary: Option<PathBuf>,

    /// Replace the node that has this name
    #[arg(long)]
    pub force: bool,
}

#[derive(clap::Args)]
pub struct NodeRmArgs {
    #[arg(value_name = "NAME", value_parser = parse_node)]
    pub name: String,

    /// Even if jobs still run there, or if nobody can tell
    #[arg(long)]
    pub force: bool,
}

#[derive(clap::Args)]
pub struct NodeRefreshArgs {
    #[arg(value_name = "NAME", value_parser = parse_node)]
    pub name: String,

    /// Install this program there, instead of the one from the release
    #[arg(long, value_name = "PATH")]
    pub runner_binary: Option<PathBuf>,
}

fn parse_node(name: &str) -> Result<String, String> {
    check_name(name).map(|()| name.to_owned())
}

fn parse_tag(tag: &str) -> Result<String, String> {
    let is_allowed = |c: char| c.is_ascii_alphanumeric() || "_-.".contains(c);
    match !tag.is_empty() && tag.chars().all(is_allowed) {
        true => Ok(tag.to_owned()),
        false => Err("a tag has letters, digits, '-', '_' and '.'".to_owned()),
    }
}

fn parse_variable(given: &str) -> Result<(String, String), String> {
    let pair = given.split_once('=');
    let pair = pair.filter(|(name, _)| ash::cmdline::is_variable(name));
    let (name, value) = pair.ok_or("expected KEY=VALUE")?;
    Ok((name.to_owned(), value.to_owned()))
}

impl Cli {
    /// Everything that `clap` knows. To build it takes a while, so once has to be
    /// enough.
    pub fn definition() -> Command {
        let mut command = Self::command();
        command.build();
        command
    }
}
