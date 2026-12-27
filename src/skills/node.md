---
name: arc-node
description: Adds, checks, lists and removes the machines that arc works with, with arc node. Use it when a new machine has to be set up for arc, when a program is not found on one, or when something does not work there.
---

# arc node

```sh
arc node add linux build@10.0.0.7 --workdir '~/work' --tag builder
arc node add gpu gpu-01                 # a Host of ~/.ssh/config
arc node ls
arc node refresh linux                  # after a change of PATH there
arc node doctor linux                   # what works, and what does not
arc node rm gpu
```

## Adding a machine

The second argument is what `ssh` is given. Ports, keys, jump hosts and the like belong into
`~/.ssh/config`. `arc` checks one thing after the other, and saves the node only if all are right:

1. `ssh` can log in without a question. `arc` never enters a password and never accepts an unknown host
   key. If one is needed, it prints the `ssh` command that a person has to run once.
2. The machine runs Linux (x86_64 or aarch64), macOS on Apple silicon, or Windows (x86_64) with its
   OpenSSH server, whatever the shell of the login is there.
3. The program can be installed in `~/.local/share/arc/`, without root.
4. The variables of the login shell are read, so that programs such as `cargo` are found.
5. A job goes on after the connection is cut. If the system ends everything at the end of a login, jobs
   are started through the user manager of systemd. If that does not help, the message says what an
   administrator can do.

- `--workdir` is the directory there that relative paths count from. Put one with `~` into quotes.
- `--env KEY=VALUE` sets a variable for every command there. **It is kept in plain text in
  `~/.config/arc/nodes.toml`.** Secrets belong into a file of the node, for `--env-file`.
- `--tag` gives the machine a word of your own. Its system and its architecture are tags by themselves.
- `--runner-binary PATH` installs this file instead of the one from the release, for a machine that is
  not like this one, if there is no release to download.

## A node with Windows

- Windows Server 2025 only lets administrators and the members of its group `OpenSSH Users` log in.
- `arc run --shell` is `cmd /C` there. For PowerShell, use `arc run --script FILE.ps1`, or
  `arc run -n NODE -- powershell -NoProfile -Command '...'`.
- Write paths with `/`, or put those with `\` into quotes, so that your own shell leaves them alone.
- An exit code outside 0 to 255 becomes 1. The first line of the output and `--json` have the real one.
- A login with a key has no password of Windows, so shared folders of the network and passwords that
  Windows keeps, such as those of Git, are out of reach. Nothing can open a window.

## Later

- A newer `arc` installs itself there at its first call. Jobs of the older one go on and can still be
  read and stopped.
- `arc node refresh` reads the variables of the login shell again. Use it if a program is not found (127)
  that a login finds.
- `arc node doctor` checks everything above once more, and says for each part whether it is right.
- `arc node rm` only forgets the machine. If jobs still run there or a forward leads there, it stops with
  125, unless you add `--force`. What is installed there stays.

## Arguments and options

{{options}}
