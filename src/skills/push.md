---
name: arc-push
description: Copies what has changed in a local directory, or a single file, to another machine with arc push, without what Git ignores. Use it before you build or test on another machine, instead of scp or rsync.
---

# arc push

```sh
arc push . linux:api
arc push . linux:api --dry-run
arc push . linux:api --include dist/config.json --exclude 'docs/**'
arc push ./app.toml linux:api/app.toml
```

```text
[linux] /home/build/api: sent 3 files (6.2 KB), deleted 1, 212 unchanged, 2.4 KB on the way, 0.3s
  - tests/old.rs
```

A relative path on the node counts from its workdir. The directory is created if it is missing.

## What is sent

- In a Git repository: the tracked files, and new ones that are not ignored, as they are in the
  worktree. No commit is needed. Files of submodules are included.
- Elsewhere: everything but what a `.gitignore` names, and common folders for builds and packages such
  as `target/` and `node_modules/`.
- `--include PATTERN` adds ignored files, and `--exclude PATTERN` leaves files out, both written like a
  line of `.gitignore`. `--exclude` counts more.
- **`.git` is never sent.** A build that asks Git for the commit finds none there.
- Only what has another content is sent, compressed. What is the same is not touched, so nothing is
  built again for it. What is written gets the time of the push.

## What is deleted

A file that you have deleted here is deleted there, if an earlier push has written it. Everything else
there stays, such as `target/` or files that somebody has made. So does a file that is still here but is
ignored or excluded now.

A push from another directory or another machine to the same place stops if it would delete files of
the earlier one, unless you add `--force`.

## Conflicts

If a file was changed on the node since the last push, or if there is another one with its name, nothing
is written. The files are listed, with exit code 125. Look at them with `arc pull` or `arc run`, and use
`--force` only if yours are to take their place.

If the connection is lost, no file is half written. Another push completes the rest.

## A single file

`arc push FILE NODE:PATH` sends one file, also one that Git ignores. If PATH is a directory or ends with
`/`, it goes into that. The same rules hold for conflicts, and nothing is deleted.

Symbolic links are sent as links. One that leads out of the directory is an error.

On a Windows node, names that Windows cannot have and files that a program there uses stop the push
before anything is written, and the message lists them. Stop the program first. Line ends stay as they
are.

## Arguments and options

{{options}}
