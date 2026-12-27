"""What runs on Windows: reads COUNT bytes in the given way."""
import os, queue, sys, threading, time
way, count = sys.argv[1], int(sys.argv[2])
if way == "echo":
    while piece := os.read(0, 65536): os.write(1, piece)
    sys.exit()
if way == "waiting":
    threading.Thread(target=os.read, args=(0, 100), daemon=True).start()
    time.sleep(0.3)
    for _ in range(count // 50000): os.write(1, bytes(50000))
    os._exit(0)
if way == "ready":
    os.write(1, b"R")
if way == "late":
    time.sleep(1)
rest, begin = count, time.time()
if way == "thread":
    q = queue.Queue()
    def read():
        n = count
        while n > 0:
            piece = os.read(0, 65536); n -= len(piece); q.put(piece)
            if not piece: break
    threading.Thread(target=read, daemon=True).start()
acked = 0
while rest > 0:
    piece = q.get() if way == "thread" else os.read(0, min(rest, 1024 if way == "small" else 65536))
    if not piece:
        break
    rest -= len(piece)
    if way in ("slow", "acks", "thread"):
        time.sleep(0.003)
    if way == "acks":
        acked += len(piece)
        while acked >= 32768:
            acked -= 32768; os.write(1, b"k")
os.write(1, f" missing {rest} after {time.time() - begin:.2f}s".encode())
