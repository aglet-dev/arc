# arc

Agent Remote Control: a command-line tool that lets AI agents run commands and move files on
other machines, through the SSH that you have already set up.

```console
$ arc push . linux:api
[linux] /home/build/api: sent 3 files (6.2 KB), 212 unchanged, 2.4 KB on the way, 0.3s

$ arc run -n linux -C api -- cargo test
[linux] #12 /home/build/api exit=101 (3.2s)
running 214 tests
[arc: lines 2-180 left out]
test parse_header ... FAILED
...
[arc] 4 error lines recognised, all shown. Full log: arc log linux#12:2-180

$ arc pull linux:api/target/release/app ./app
```

- **A job does not need the connection.** If the network fails, or if `arc` is interrupted or
  killed, the command goes on, and `arc wait` gets its result as if nothing had happened. However
  often a call is repeated on the way, the command runs once.
- **Long output costs little.** The other machine keeps the whole log and sends only the part
  that matters: of a failure, the lines that look like errors with what belongs to them.
- **No quotes inside quotes.** What stands after `--` reaches the program on the other machine
  as it is, whatever shell there is.
- **Only what has changed is sent.** `arc push` leaves out what Git ignores, so no `target/`
  travels by accident, and it does not overwrite what somebody has changed on the other side.
- **Nothing to set up there.** `arc` installs itself in the home directory, without root. No
  service stays there, and no port is opened.
- **Several machines at once.** Each has its own part of the output, and one that does not answer is
  never taken for a success.
- **Several agents can share a machine.** Each job belongs to a session, and no agent ends the
  jobs of another one by accident.

**Status: early release.** Options and output may still change before 1.0. [REQ.md](REQ.md) (in
Chinese) has the whole plan.

It runs on macOS on Apple silicon and on Linux (x86_64 and aarch64), on both sides. The other
machine can also be a [Windows](#windows) (x86_64). It is the
fourth tool of [aglet.dev](https://aglet.dev), after [ard](https://github.com/aglet-dev/ard)
(read), [aed](https://github.com/aglet-dev/aed) (edit) and
[ash](https://github.com/aglet-dev/ash) (run), whose rules for commands and output it shares.

## Installing

**If you still have the older `arc` of `agent-rt/arc`, remove it first.** That one is no longer
maintained, and both programs have the same name but mean other things by it. This `arc` neither
reads nor changes the settings of the old one.

On a Mac with Apple silicon:

```sh
version=0.2.0
target=aarch64-apple-darwin
url=https://github.com/aglet-dev/arc/releases/download/v$version
curl -fLO "$url/arc-$version-$target.tar.gz"
curl -fLO "$url/SHA256SUMS"
grep "$target.tar.gz" SHA256SUMS | shasum -a 256 -c -
tar -xzf "arc-$version-$target.tar.gz"
mkdir -p ~/.local/bin
mv "arc-$version-$target/arc" ~/.local/bin/arc
```

On Linux, `target` is `x86_64-unknown-linux-musl` or `aarch64-unknown-linux-musl`, and `sha256sum`
takes the place of `shasum -a 256`. These programs need no library of the system. Only your own
machine needs this: `arc node add` installs `arc` on the others.

`~/.local/bin` has to be on `PATH`. If `arc --version` is not found, add
`export PATH="$HOME/.local/bin:$PATH"` to the startup file of your shell.

The program for macOS is not signed or notarized. A file fetched with `curl` as above runs. If you
used a browser, macOS refuses to open it until you remove the mark, after a look at the sum:
`xattr -d com.apple.quarantine ~/.local/bin/arc`.

Or build it, which takes [Rust](https://rustup.rs) and a C compiler:

```sh
git clone --recurse-submodules --branch v0.2.0 https://github.com/aglet-dev/arc
cd arc
cargo build --release --bin arc
```

A program built like this is no release. For a node of another system, it needs
`--runner-binary`, as there is nothing that it could download.

The program is `target/release/arc`. It needs `ssh`, and nothing else.

## Machines

```sh
arc node add linux build@10.0.0.7 --workdir '~/work'
arc node add gpu gpu-01              # a Host of ~/.ssh/config
arc node ls
arc status                           # which of them answer, and what runs there
arc node doctor linux                # check everything again
arc node rm gpu
```

`arc` starts the `ssh` of your system, so ports, keys and jump hosts belong into `~/.ssh/config`.
It never sees a password or a key, and never waits for one: the login has to work without a
question. It does not accept an unknown host key either. If one of these is missing, it prints
the `ssh` command to run once by hand.

`arc node add` installs the same version of `arc` in `~/.local/share/arc/` there, reads the
variables of the login shell, so that `cargo` or `node` are found, and tries whether a job goes on
after the connection is cut. Some systems end everything at the end of a login. Then it starts
jobs in a scope of the user manager of systemd, and if that does not help either, it says what an
administrator can do.

If both machines have the same system, it installs a copy of itself, and otherwise the program of
the release, after a check of its SHA-256 sum. `--runner-binary PATH` takes another file. A newer
`arc` installs itself there at its first call. Older versions stay for as long as a job of them
runs, and 7 days longer. Two versions can use a machine at the same time. If one meets something that
only a newer one can read, it says so and leaves it alone.

Whatever `ssh` can reach is a node: a machine in the same network or in one of Tailscale, one
behind a jump host, or one behind a NAT with a program such as
`tailcat` as its `ProxyCommand`:

```text
Host home-box
    ProxyCommand tailcat ADDRESS 22
```

Such an address is a credential by itself. Limit who can use it, with `--allow` of `tailcat`.

## Windows

```sh
arc node add win lin@192.168.1.20
arc run -n win -C api -- cargo test
arc run -n win --script ./fix.ps1 -- first
```

A machine with Windows 10, Windows Server 2019 or later is a node like any other, as soon as you can
log in to its own OpenSSH server with a key. It needs no administrator, no other settings and no
certain login shell. `arc` itself is called on a Mac or on Linux: Windows only has the other side.

- `--shell` runs `cmd /C`. For PowerShell, use `--script FILE.ps1`, or `-- powershell -Command ...`.
- Variables are those that the user has at that moment, so a program that was just installed is found
  without a restart of the server. Profiles of PowerShell are not read.
- Exit codes outside 0 to 255 become 1, so that none of them looks like a success. The output and
  `--json` have the real one.
- A push stops before it writes anything if Windows cannot have one of the names, or if a program uses one
  of the files.
- **A login with a key has no password of Windows.** So shared folders of the network and passwords that
  Windows keeps for the user, such as those of Git, are out of reach. That is a rule of Windows.
- Nothing can open a window there.

## Running

```sh
arc run -n linux -C api -- cargo test --lib                      # a program and its arguments
arc run -n linux -C api 'cargo build && cargo test'              # a command line
arc run -n linux --shell 'for f in *.rs; do wc -l "$f"; done'    # a text for sh
arc run -n linux --script ./fix.sh -- first second               # a script of this machine
```

The first three are those of `ash`. A script is sent along, so it does not have to be on the node.
What runs it is in its `#!` line, and without one its extension decides. `--script -` takes it from
the standard input.

| Option | Meaning |
| :-- | :-- |
| `-n NODE` | The machine, which always has to be named. Can be repeated |
| `--tag TAG`, `--all` | Every machine that has the tag, or all of them |
| `-j N` | So many machines at the same time, 4 by default |
| `--skip-offline` | Machines that do not answer do not change the exit code |
| `--fail-fast` | After a failure, end the command on the other machines |
| `-C DIR` | A directory there. A relative path counts from the workdir of the node |
| `--env-file PATH` | Read variables from this file of the node. Their values are shown as `***` |
| `--detach-after DURATION` | Time until `arc` returns, 15 seconds by default. The command goes on |
| `--timeout DURATION` | Time until a command is ended, 30 minutes by default, `0` for none |
| `--max-chars N` | Characters shown of one machine, 8000 by default |
| `--max-total-chars N` | Characters shown of all together, 24000 by default |
| `--raw` | Print the output as it came |
| `--json` | One JSON object |

| Exit code | Meaning |
| :-- | :-- |
| That of the command | |
| 75 | The command still runs, or the connection is lost and nobody knows yet |
| 124 | The time limit |
| 125 | `arc` itself: a mistake in the call, or a machine that does not answer. Nothing was run there |
| 126, 127 | The program cannot be executed, or was not found |
| 128 + N | Ended by signal N |

## Several machines

```sh
arc run -n linux -n gpu -C api -- cargo test
arc run --tag gpu -- uname -a       # a tag of `arc node add`, or linux, macos, windows, x86_64 ...
arc run --all --skip-offline -- uptime
```

```text
[linux] #12 /home/build/api exit=0 (3.2s)
...

[gpu] unreachable: connection timed out

[arc] 2 nodes: 1 ok, 1 unreachable (gpu)
      Retry: `arc run -n gpu -C api -- cargo test`
```

The output is never mixed, and the last lines name every machine on which something is not as it
should be. A name or a tag that is unknown runs nothing at all. A machine that does not answer does not
stop the others, but the exit code is then 125, unless `--skip-offline` is given. In all, it is that
of the first failure, or else 125 if nothing was run somewhere, or else 75 if a command still runs, and
0 only if all have succeeded.

With `--fail-fast`, a failure ends the command on the others. `arc` on this side sees to that, so it no
longer works once `arc` has returned. With `-j 1` and enough time in `--detach-after`, one machine
follows the other, and none after a failure.

## Jobs

```sh
arc wait linux#12                                # the result, when it is there
arc start linux:api-srv -C api --wait-port 3000 -- npm run dev    # a server
arc log linux:api-srv --tail 30
arc log linux#12:22-240
arc stop linux:api-srv
arc stop linux --all                             # every job of this session
```

`arc start` is for what does not end by itself, so it has no time limit. It can wait until a port is open
(`--wait-port`), an address answers (`--wait-http`) or a line of the output matches (`--wait-pattern`).

**Only `arc stop`, the time limit and a restart of the machine end a job.** Ctrl-C ends `arc`,
and prints how to go on. If the connection is lost, `arc` tries for 10 seconds to get it back, and
then returns with 75.

A job belongs to the session that has started it: that of `--session`, `ARC_SESSION` or
`ASH_SESSION`, or else of Claude Code, or else of the Git worktree. Others can read it, but need
`--force` to stop it. That prevents accidents, and protects nothing: whoever can log in to the same
account can end everything.

## Files

```sh
arc push . linux:api
arc push . linux:api --dry-run
arc push ./app.toml linux:api/app.toml
arc pull linux:api/target/release/app ./app
```

- In a Git repository, a push has the tracked files and those that are new but not ignored, as they
  are in the worktree, also of submodules. Elsewhere, it follows `.gitignore` and leaves out
  common folders for builds. `--include` and `--exclude` change that. `.git` is never pushed.
- Files that you have deleted are deleted there, but only if an earlier push has written them.
  Everything else there stays, such as `target/`.
- A file that was changed there is a conflict. Then nothing is written, and the files are listed.
  `--force` takes yours.
- Files get the time of the push, so that `cargo` and `make` see that they are new. What has not
  changed is not touched.

## Ports

```sh
arc forward -n linux 8080                # localhost:8080 here is localhost:8080 there
arc forward -n linux 18080:8080          # another port here, and 0 for any that is free
arc forward -n linux 5432:db.internal:5432
arc forward --list
arc forward --stop 8080
```

The command returns at once, and the port stays until it is stopped or this machine restarts, also
while the network is gone. Only this machine can use it, unless `--listen` gives another address.

## Use by agents

`arc --help` is written for agents, not for people. It prints an [Agent
Skill](https://agentskills.io/specification), that is a whole `SKILL.md`. `arc skills COMMAND` prints
one for each command, with all of its options. Save the first one where the agent looks for skills,
and it leads to the others. For Claude Code, that is:

```sh
mkdir -p ~/.claude/skills/arc
arc --help > ~/.claude/skills/arc/SKILL.md
```

## What is kept, and where

- Here, `~/.config/arc/nodes.toml` has the machines, with the values of `--env` in plain text.
- There, `~/.local/state/arc/` has the logs and what is known of each job, for 7 days after its end.
  **A log has every secret that a command has printed**, and the record has the whole command, so do
  not write secrets into it. Only the user of the account can read them.
- `/tmp/arc-UID/` has the open connections, which end after two minutes without a call.

`arc` sends nothing anywhere else.

## Developing

```sh
cargo test
```

The tests start an `sshd` of their own on this machine, as the user who runs them, and cut the
connection to it. They need `sshd` in `/usr/sbin`, and `zsh` and `fish`.

After a change of `Cargo.lock`, run `tools/notices.py`, which writes `THIRD-PARTY-LICENSES`.

## License

[MIT](LICENSE). [THIRD-PARTY-LICENSES](THIRD-PARTY-LICENSES) has the licenses of the code by others
that the program contains.
