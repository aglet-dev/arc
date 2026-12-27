import subprocess, sys, threading, time
to, program, ssh = sys.argv[1], sys.argv[2], sys.argv[3:]
N = 8_000_000
def run(name, way, window=None, piece=65536, extra=()):
    said = []
    for _ in range(3):
        start = time.time()
        p = subprocess.Popen([*ssh, "-T", "-o", "BatchMode=yes", "-o", "LogLevel=ERROR", *extra, to,
                              f"python {program} {way} {N}"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, bufsize=0)
        sent, acked = [0], threading.Semaphore((window or 0) // 32768)
        out = bytearray()
        def listen():
            while got := p.stdout.read(4096):
                out.extend(got)
                for _ in range(got.count(b"k")): acked.release()
        t = threading.Thread(target=listen, daemon=True); t.start()
        def send():
            try:
                if way == "ready":
                    while b"R" not in out: time.sleep(0.001)
                while sent[0] < N:
                    if window: acked.acquire()
                    size = min(32768 if window else piece, N - sent[0])
                    data = bytes(size); at = 0
                    while at < size: at += p.stdin.write(data[at:])
                    sent[0] += size
            except OSError: pass
        s = threading.Thread(target=send, daemon=True); s.start()
        t.join(7)
        good = not t.is_alive()
        p.kill()
        said.append(("ok" if good and b"missing 0" in out else f"STUCK sent={sent[0]} {bytes(out[-60:])!r}") + f" {time.time()-start:.1f}s")
    print(f"{name:<22} {' | '.join(said)}", flush=True)
run("fast", "fast")
def both(name, way):
    said = []
    for _ in range(3):
        start = time.time()
        p = subprocess.Popen([*ssh, "-T", "-o", "BatchMode=yes", "-o", "LogLevel=ERROR", to, f"python {program} {way} {N}"],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, bufsize=0)
        def send():
            try:
                data = memoryview(bytes(N)); at = 0
                while way == "echo" and at < N: at += p.stdin.write(data[at:at + 65536])
            except OSError: pass
        threading.Thread(target=send, daemon=True).start()
        got = [0]
        def listen():
            while got[0] < N and (piece := p.stdout.read(65536)): got[0] += len(piece)
        t = threading.Thread(target=listen, daemon=True); t.start(); t.join(8)
        p.kill()
        said.append(f"{got[0]} {time.time()-start:.1f}s")
    print(f"{name:<22} {' | '.join(said)}", flush=True)
both("both ways at once", "echo")
both("one waits, one writes", "waiting")
