#!/usr/bin/env python3
"""Stdlib-only WebSocket handshake probe: positive + negative auth/origin cases.
usage: handshake-check.py HOST PORT tokens.jsonl"""
import base64, json, os, socket, struct, sys

host, port, tokfile = sys.argv[1], int(sys.argv[2]), sys.argv[3]
toks = [json.loads(l) for l in open(tokfile)]

def read_frame(f):
    h = f.read(2)
    if len(h) < 2: return None
    ln = h[1] & 0x7F
    if ln == 126: ln = struct.unpack(">H", f.read(2))[0]
    elif ln == 127: ln = struct.unpack(">Q", f.read(8))[0]
    return f.read(ln)

def attempt(token, origin="http://localhost:5173", path="/ws"):
    s = socket.create_connection((host, port), timeout=5)
    key = base64.b64encode(os.urandom(16)).decode()
    q = f"?token={token}" if token else ""
    req = (f"GET {path}{q} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
           f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n" + (f"Origin: {origin}\r\n" if origin else "") + "\r\n")
    s.sendall(req.encode())
    f = s.makefile("rb")
    status = f.readline().decode().strip()
    code = int(status.split()[1]) if status else 0
    first = None
    if code == 101:
        while f.readline().strip(): pass
        # The protocol only sends `ready` after a client `hello`; wait for it, skipping presence frames.
        payload = b'{"type":"hello"}'
        mask = os.urandom(4)
        s.sendall(bytes([0x81, 0x80 | len(payload)]) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))
        for _ in range(20):
            fr = read_frame(f)
            if fr is None:
                break
            if b'"type":"ready"' in fr:
                first = fr
                break
    s.close()
    return code, first

good = toks[0]["token"]
cases = [
    ("valid token + allowed origin", good, "http://localhost:5173", 101),
    ("no token", "", "http://localhost:5173", 401),
    ("garbage token", "abc.def.ghi", "http://localhost:5173", 401),
    ("tampered signature", good[:-4] + ("AAAA" if not good.endswith("AAAA") else "BBBB"), "http://localhost:5173", 401),
    ("valid token, foreign origin", good, "http://evil.example", 403),
    ("valid token, empty origin", good, "", 403),
]
fail = 0
for name, tok, org, want in cases:
    code, first = attempt(tok, org)
    ok = code == want
    fail += not ok
    print(f"{'PASS' if ok else 'FAIL'}  {name}: got {code}, want {want}" + (f"  first_frame={first[:120]!r}" if first else ""))
sys.exit(1 if fail else 0)
