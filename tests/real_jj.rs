//! Temporary: what the real `jj` makes, and what the published 0.2.0 and this
//! program push of it.
mod common;

use std::path::Path;
use std::process::Command;
use std::{env, fs};

use common::{Bench, find, finish, put};

fn jj(bench: &Bench, dir: &Path, args: &[&str]) {
    let mut jj = Command::new(find("jj"));
    jj.current_dir(dir)
        .env("HOME", &bench.near)
        .env("XDG_CONFIG_HOME", bench.near.join(".config"))
        .args([
            "--config",
            "user.name=x",
            "--config",
            "user.email=x@example.com",
        ])
        .args(args);
    let output = finish(jj).ok();
    println!("-- jj {args:?}\n{}{}", output.out, output.error);
}

fn show(what: &str, dir: &Path) {
    println!("== {what}");
    if !dir.exists() {
        println!("   (not there)");
        return;
    }
    let all = arc::tree::list_all(dir).unwrap();
    let mine = all.iter().filter(|path| path.starts_with(".jj"));
    let git = dir.join(".git").symlink_metadata();
    let git = git.map(|git| if git.is_dir() { "folder" } else { "file" });
    println!(
        "   {} files, {} of .jj, .git is {git:?}",
        all.len(),
        mine.count()
    );
    for path in all
        .iter()
        .filter(|path| !path.starts_with(".git") && !path.starts_with(".jj"))
    {
        println!("   {}", path.display());
    }
    for small in [".jj/.gitignore", ".jj/repo", ".jj/repo/store/git_target"] {
        if let Ok(text) = fs::read_to_string(dir.join(small)) {
            println!("   {small} = {text:?}");
        }
    }
}

fn fill(dir: &Path) {
    put(dir, ".gitignore", "/target\n*.env\n");
    put(dir, "src/main.rs", "fn main() {}\n");
    put(dir, "src/target/mod.rs", "// not built\n");
    put(dir, "target/big", "built");
    put(dir, "secret.env", "A=1\n");
}

#[test]
fn real() {
    let bench = Bench::new();
    let near = &bench.near;
    let pure = near.join("pure");
    let both = near.join("both");
    fs::create_dir_all(&pure).unwrap();
    fs::create_dir_all(&both).unwrap();
    jj(&bench, &pure, &["git", "init", "--no-colocate"]);
    jj(&bench, &both, &["git", "init", "--colocate"]);
    for dir in [&pure, &both] {
        fill(dir);
        jj(&bench, dir, &["commit", "-m", "one"]);
        jj(&bench, dir, &["log"]);
        jj(&bench, dir, &["file", "list", "-r", "@-"]);
    }
    jj(&bench, &pure, &["workspace", "add", "../pure-2"]);
    jj(&bench, &both, &["workspace", "add", "../both-2"]);
    jj(&bench, &both, &["workspace", "add", "target/inside"]);
    jj(&bench, &near.join("pure-2"), &["log"]);
    jj(&bench, &near.join("pure-2"), &["file", "list"]);
    let places = ["pure", "both", "pure-2", "both-2", "both/target/inside"];
    for name in places {
        put(&near.join(name), "new.txt", "not recorded yet");
        put(&near.join(name), "local.env", "A=1\n");
        show(&format!("here: {name}"), &near.join(name));
    }
    let old = env::var("OLD_ARC").unwrap();
    let to = bench.far.join(".local/share/arc/0.2.0/arc");
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    fs::copy(&old, to).unwrap();
    for (label, program) in [("old", old.as_str()), ("new", env!("CARGO_BIN_EXE_arc"))] {
        for name in places {
            let there = format!("{label}-{}", name.replace('/', "-"));
            // The same settings as any other call, with another program
            let like = bench.command(&["push", name, &format!("box:{there}")]);
            let mut command = Command::new(program);
            command.args(like.get_args()).current_dir(near);
            for (key, value) in like.get_envs() {
                match value {
                    Some(value) => command.env(key, value),
                    None => command.env_remove(key),
                };
            }
            let output = command.output().unwrap();
            println!(
                "{label} {name}: {:?}\n{}{}",
                output.status.code(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            show(&format!("there: {there}"), &bench.far.join(&there));
        }
    }
    // The new program after the old one, in the same place
    jj(&bench, &pure, &["commit", "-m", "two"]);
    put(&pure, "src/main.rs", "changed");
    let output = bench.arc(&["push", "pure", "box:old-pure"]);
    println!("new after old: {output:?}");
    show("there: old-pure", &bench.far.join("old-pure"));
}
