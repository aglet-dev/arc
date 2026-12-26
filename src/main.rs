mod cli;
mod commands;
mod skills;

use std::ffi::OsString;
use std::process::ExitCode;

use arc::model::{Envelope, Error, exit};
use arc::{deploy, remote_env, runner, survival};
use clap::error::ErrorKind;
use clap::{Command, FromArgMatches};
use cli::{Cli, Subcommand};
use commands::{Context, Response};

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    if let Some(code) = hidden(&args) {
        return code;
    }
    let mut definition = Cli::definition();
    let is_json = args.iter().skip(1).any(|arg| arg == "--json");
    let parsed = definition
        .try_get_matches_from_mut(&args)
        .and_then(|matches| Cli::from_arg_matches(&matches));
    match parsed {
        Ok(cli) => execute(cli),
        Err(error) => explain(&error, &definition, &args, is_json).print(),
    }
}

/// What `arc` starts of itself, on either side.
fn hidden(args: &[OsString]) -> Option<ExitCode> {
    let argument = |index: usize| args.get(index).cloned();
    let result = match args.get(1)?.to_str()? {
        ash::supervisor::COMMAND => ash::supervisor::main().map_err(|error| error.to_string()),
        ash::cleanup::COMMAND => ash::cleanup::main().map_err(|error| error.to_string()),
        remote_env::COMMAND => remote_env::main(argument(2)).map_err(|error| error.to_string()),
        survival::COMMAND => survival::main(argument(2)).map_err(|error| error.to_string()),
        deploy::INSTALL => {
            let sum = argument(2).and_then(|sum| sum.into_string().ok());
            deploy::install_self(sum.as_deref())
        }
        _ => return None,
    };
    Some(match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    })
}

fn execute(cli: Cli) -> ExitCode {
    let context = Context { is_json: cli.json };
    let name = cli.command.name();
    let result = match cli.command {
        Subcommand::Node(command) => commands::node::node(&context, command),
        Subcommand::Skills { command } => skill(command.as_deref(), cli.json),
        Subcommand::Runner { jobs, .. } => return runner::main(jobs),
    };
    let response = result.unwrap_or_else(|error| Response::refused(Some(name), error, cli.json));
    response.print()
}

/// Answers what `clap` did not take, or a wish for help.
fn explain(
    error: &clap::Error,
    definition: &Command,
    args: &[OsString],
    is_json: bool,
) -> Response {
    let mut words = args.iter().skip(1).map(|arg| arg.to_string_lossy());
    let command = words.find(|word| !word.starts_with('-'));
    match error.kind() {
        ErrorKind::DisplayHelp => Response::said(skills::of(command.as_deref()).text),
        ErrorKind::DisplayVersion => Response::said(error.to_string()),
        ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => Response {
            error: skills::of(command.as_deref()).text,
            exit: exit::FAILURE,
            ..Response::said(String::new())
        },
        _ => {
            let message = error.to_string();
            let message = message.trim().strip_prefix("error: ").unwrap_or(&message);
            let mut names = definition.get_subcommands().map(Command::get_name);
            // The definition has the name for as long as the program runs.
            let name = names.find(|name| Some(*name) == command.as_deref());
            let name = name.map(|name| &*name.to_owned().leak());
            Response::refused(name, Error::usage(message.trim()), is_json)
        }
    }
}

fn skill(command: Option<&str>, is_json: bool) -> Result<Response, Error> {
    let skill = skills::find(command)?;
    Ok(match is_json {
        true => Response::json(&Envelope::new("skills", true, &skill), 0),
        false => Response::said(skill.text),
    })
}
