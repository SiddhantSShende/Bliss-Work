"""Measure how long a slowapi/limits Redis hit blocks when Redis accepts TCP but never replies.
usage: stall_limiter.py <before|after>   (BEFORE = current code: no socket timeouts; AFTER = storage_options timeouts)"""
import socket, sys, threading, time
sys.path.insert(0, "/home/blisswork/.cache/bliss-svc-site/task-svc-cp313")
from limits import parse
from slowapi import Limiter

mode = sys.argv[1]
srv = socket.socket(); srv.bind(("127.0.0.1", 0)); srv.listen(16)
port = srv.getsockname()[1]
conns = []
def accept():
    while True:
        try: conns.append(srv.accept()[0])   # accept, never answer
        except OSError: return
threading.Thread(target=accept, daemon=True).start()

kw = dict(key_func=lambda r: "k", default_limits=["600/minute"], headers_enabled=True,
          storage_uri=f"redis://127.0.0.1:{port}/0", swallow_errors=True)
if mode == "after":
    kw["storage_options"] = {"socket_timeout": 0.25, "socket_connect_timeout": 0.25}
lim = Limiter(**kw)
item = parse("600/minute")
res = []
def hit():
    t = time.perf_counter()
    try: lim.limiter.hit(item, "bench")
    except Exception as e: res.append(("exc:" + type(e).__name__, time.perf_counter() - t)); return
    res.append(("ok", time.perf_counter() - t))
th = threading.Thread(target=hit, daemon=True); th.start(); th.join(timeout=4.0)
if th.is_alive(): print(f"{mode}: STILL BLOCKED after 4.0s (no timeout)")
else: print(f"{mode}: returned {res[0][0]} after {res[0][1]*1000:.0f} ms")
