"""Looks at the ssh server of Windows through a real connection to itself."""

import base64
import hashlib
import os
import subprocess
import sys
import time

PROBE = open(sys.argv[1], "rb").read()
SSH = r"C:\Windows\System32\OpenSSH\ssh.exe"
KEY = os.path.expanduser(r"~\.ssh\id_ed25519")
DATA = bytes(range(256)) * 1200 + b"\r\n\n\x1a\x00tail"


def ssh(user, command, data=b"", limit=12, kill_after=None):
    args = [SSH, "-T", "-i", KEY, "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=accept-new",
            f"{user}@localhost", command]
    start = time.time()
    if kill_after is not None:
        process = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                   stderr=subprocess.STDOUT)
        time.sleep(kill_after)
        process.kill()
        return -9, process.stdout.read(), b"", time.time() - start
    try:
        done = subprocess.run(args, input=data, capture_output=True, timeout=limit)
        return done.returncode, done.stdout, done.stderr, time.time() - start
    except subprocess.TimeoutExpired as error:
        return "TIMEOUT", error.stdout or b"", error.stderr or b"", time.time() - start


def show(name, result):
    code, out, error, took = result
    text = (out + (b" | ERR " + error if error else b"")).decode("utf-8", "replace").strip()
    print(f"  {name:<28} exit={code} {took:5.2f}s {text[:700]}", flush=True)


def encoded(script):
    text = base64.b64encode(script.encode("utf-16-le")).decode()
    return f"powershell -NoProfile -NonInteractive -EncodedCommand {text}"


INSTALL = r"""
$ErrorActionPreference='Stop'
$ProgressPreference='SilentlyContinue'
$d=Join-Path $env:USERPROFILE '.local\share\arc\0'
[void][IO.Directory]::CreateDirectory($d)
$i=[Console]::OpenStandardInput()
$f=[IO.File]::Create((Join-Path $d 'probe.exe'))
$b=New-Object byte[] 65536
$n=SIZE
while($n -gt 0){$c=$i.Read($b,0,[Math]::Min($n,$b.Length));if($c -le 0){break};$f.Write($b,0,$c);$n-=$c}
$f.Close()
"installed, missing $n"
"""

INSTALL = INSTALL.replace("SIZE", str(len(PROBE)))

SHELLS = {
    "cmd": None,
    "powershell": r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
    "pwsh": r"C:\Program Files\PowerShell\7\pwsh.exe",
    "bash": r"C:\Program Files\Git\bin\bash.exe",
}


def set_shell(path):
    key = r"HKLM:\SOFTWARE\OpenSSH"
    script = f"New-ItemProperty -Path '{key}' -Name DefaultShell -Value '{path}' -Force" if path \
        else f"Remove-ItemProperty -Path '{key}' -Name DefaultShell -ErrorAction SilentlyContinue"
    subprocess.run(["powershell", "-Command", script], capture_output=True)


SSHES = {"windows": SSH, "git": r"C:\Program Files\Git\usr\bin\ssh.exe"}


def transfer(user, name, command, data, expected):
    for client, program in SSHES.items():
        args = [program, "-T", "-i", KEY, "-o", "BatchMode=yes",
                "-o", "StrictHostKeyChecking=accept-new", f"{user}@localhost", command]
        start = time.time()
        try:
            done = subprocess.run(args, input=data, capture_output=True, timeout=12)
            code, out = done.returncode, done.stdout
            error = done.stderr
        except subprocess.TimeoutExpired as gone:
            code, out, error = "TIMEOUT", gone.stdout or b"", gone.stderr or b""
        same = "all" if out == expected else "a part" if expected.startswith(out) else "NOT"
        print(f"  {name:<24} {client:<8} exit={code} {time.time() - start:5.2f}s same={same} "
              f"{len(out)}/{len(expected)} {'' if same == 'all' else error[:150]}", flush=True)


BIG = bytes(range(256)) * 80_000
SUM = lambda data: f"{len(data)} {sum(data)}\n".encode()


for user in sys.argv[2:]:
    set_shell(None)
    w = r".local\share\arc\0\probe.exe"
    show("install", ssh(user, encoded(INSTALL), PROBE, 60))
    print(f"== {user}: what stays", flush=True)
    out = ssh(user, "echo %USERPROFILE%")[1].decode().strip()
    for way in ["plain", "breakaway", "quiet", "cim"]:
        mark = f"{out}\\stay-{way}"
        show(way, ssh(user, f"{w} stay {way} {mark}"))
        time.sleep(2)
        first = open(mark).read() if os.path.exists(mark) else None
        time.sleep(1)
        second = open(mark).read() if os.path.exists(mark) else None
        print(f"    alive={first is not None and first != second}: {second}", flush=True)
    # The runner itself, once the client is gone.
    mark = f"{out}\\cut"
    show("cut", ssh(user, f"{w} sleep {mark}", kill_after=3))
    for pause in [0.5, 2, 10, 20]:
        time.sleep(pause)
        first = open(mark).read() if os.path.exists(mark) else None
        time.sleep(0.6)
        print(f"    alive={first is not None and first != open(mark).read()} after {pause}s more", flush=True)
    show("end of input", ssh(user, encoded("[Console]::In.ReadToEnd().Length"), b"abc"))
    show("end of input, cmd", ssh(user, "findstr x", b"xyz\r\n"))
    for shell, path in SHELLS.items():
        set_shell(path)
        print(f"== {user} with {shell}", flush=True)
        show("first question", ssh(user, "echo arc-system-begin; uname -s; uname -m; echo arc-system-end"))
        d = r".local\\share\\arc\\0\\probe.exe"
        small = DATA[:3000]
        transfer(user, "double backslashes", f"{d} echo", small, small)
        transfer(user, "cmd //c", f"cmd //c {d} echo", small, small)
        transfer(user, "tilde, no .exe", "~/.local/share/arc/0/probe echo", small, small)
        transfer(user, "to it", f"cmd //c {d} sink {len(BIG)}", BIG, SUM(BIG))
        transfer(user, "from it", f"cmd //c {d} source {len(BIG)}", b"", BIG)
        transfer(user, "both ways", f"cmd //c {d} echo", DATA, DATA)
    set_shell(None)
    # A program that runs can be moved out of the way, but not replaced.
    folder = f"{out}\\.local\\share\\arc\\0"
    runs = subprocess.Popen([f"{folder}\\probe.exe", "sleep", f"{out}\\running"])
    time.sleep(1)
    for name, act in {
        "delete": lambda: os.remove(f"{folder}\\probe.exe"),
        "replace": lambda: (open(f"{folder}\\new", "wb").write(b"x"),
                            os.replace(f"{folder}\\new", f"{folder}\\probe.exe")),
        "move away": lambda: os.replace(f"{folder}\\probe.exe", f"{folder}\\old"),
    }.items():
        try:
            act()
            print(f"  {name}: works", flush=True)
        except OSError as error:
            print(f"  {name}: {error}", flush=True)
    runs.kill()
