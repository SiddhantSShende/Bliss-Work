#!/usr/bin/env python3
"""A deterministic list of finite doubles (as u64 bit patterns): edges, decade boundaries +-1 ulp,
'human' decimals, and uniformly random bit patterns."""
import json, math, random, struct, sys

def bits(f): return struct.unpack("<Q", struct.pack("<d", f))[0]
def val(b): return struct.unpack("<d", struct.pack("<Q", b))[0]

rnd = random.Random(20261117)
out = set()
for f in (0.0, -0.0, 5e-324, 2.2250738585072014e-308, 1.7976931348623157e308, 1.0, -1.0, 0.1, 0.5, 100.0, 123456789.123):
    out.add(bits(f))
for e in range(-330, 310):
    for m in (1, 1.5, 9.999999999999999, 2.5, 5):
        try:
            f = float(f"{m}e{e}")
        except OverflowError:
            continue
        if math.isfinite(f):
            for d in (-1, 0, 1):
                b = bits(f) + d
                if 0 <= b < (1 << 64) and math.isfinite(val(b)):
                    out.add(b)
for _ in range(6000):
    k = rnd.randint(-8, 12); d = rnd.randint(0, 9)
    out.add(bits(round(rnd.random() * 10 ** k, d)))
    out.add(bits(-round(rnd.random() * 10 ** k, d)))
while len(out) < 15000:
    b = rnd.getrandbits(64)
    if math.isfinite(val(b)):
        out.add(b)
json.dump(sorted(out), sys.stdout)
