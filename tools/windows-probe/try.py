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


def echo(user, name, command):
    code, out, error, took = ssh(user, command, DATA)
    same = out == DATA
    print(f"  echo {name:<23} exit={code} {took:5.2f}s same={same} {len(out)}/{len(DATA)} "
          f"{'' if same else (out[:80], error[:200])}", flush=True)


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
    for pause in [0.5, 2, 5]:
        time.sleep(pause)
        first = open(mark).read()
        time.sleep(0.6)
        print(f"    alive={first != open(mark).read()} after {pause}s more", flush=True)
    show("end of input", ssh(user, encoded("[Console]::In.ReadToEnd().Length"), b"abc"))
    show("end of input, cmd", ssh(user, "findstr x", b"xyz\r\n"))
    for shell, path in SHELLS.items():
        set_shell(path)
        print(f"== {user} with {shell}", flush=True)
        show("first question", ssh(user, "echo arc-system-begin; uname -s; uname -m; echo arc-system-end"))
        show("install", ssh(user, encoded(INSTALL), PROBE, 60))
        w = r".local\share\arc\0\probe.exe"
        u = ".local/share/arc/0/probe.exe"
        show("info", ssh(user, f"{w} info"))
        echo(user, "back", f"{w} echo")
        echo(user, "tilde", f"~/{u} echo")
        echo(user, "tilde back", f"~\\{w} echo")
        echo(user, "slash", f"{u} echo")
        echo(user, "cmd /c", f"cmd /c {w} echo")
        echo(user, "Start-Process", f"Start-Process -NoNewWindow -Wait {w} echo")
        echo(user, "encoded Start-Process", encoded(f"Start-Process -NoNewWindow -Wait {w} echo"))
