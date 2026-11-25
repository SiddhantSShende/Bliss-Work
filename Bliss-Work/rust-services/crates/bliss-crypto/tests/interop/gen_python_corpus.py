#!/usr/bin/env python3
"""Produce the Python -> Rust corpus with the REAL crypto.py (run inside the legacy image).

    gen_python_corpus.py OUT.json

For several KEK configurations (ASCII, non-ASCII passphrase, long salt) and several orgs
(including a non-ASCII org id, which matters because it is the AAD) this creates keys,
encrypts a spread of plaintexts, ROTATES twice (so rows span versions 1..3 with retired
flags) and encrypts again; plus blind indexes for a Unicode-heavy input list.
"""
import asyncio, json, random, sys
import crypto
from fakeconn import FakeConn, settings, file_sha256

KEKS = [
    {"id": "ascii",   "passphrase": "py-interop-passphrase-1", "salt": "py-interop-salt-0123456789abcdef", "version": 1, "blind_index_secret": "blind-secret-one"},
    {"id": "unicode", "passphrase": "pässwörd-日本語-😀",       "salt": "sälz-ünï-0123456789-日本語-xyz",  "version": 7, "blind_index_secret": "blind-ünï-日本語-secret"},
    {"id": "longsalt", "passphrase": "p" * 200,                 "salt": "s" * 100,                          "version": 2, "blind_index_secret": "x" * 64},
]
ORGS = ["11111111-1111-1111-1111-111111111111", "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee", "ørg-✓-日本"]
PLAINTEXTS = ["", "a", "hello world", "ünï日本語😀", "line1\nline2\r\n\ttab", "\x00nul\x01ctl", " sep ", "x" * 10000,
              "{\"json\": [1, 2, 3], \"k\": \"v\"}", "user@example.com", "  padded  ", "é" * 500]

BLIND_INPUTS = [
    "User@Example.com", "  user@example.com  ", "USER@EXAMPLE.COM", "", " ", "a", "A",
    "İstanbul", "ISTANBUL", "ΑΣ", "ΑΣ ", "ΟΔΥΣΣΕΥΣ", "Σ", "ς", "straße", "STRASSE", "ǅ", "ǈ", "ǋ", "ﬃ", "ŉ",
    " nbsp ", " em ", "　ideo　", "\u001cfs\u001d", "\u001ers\u001f", "\u0085nel\u0085",
    "​zwsp​", "﻿bom", "᠎mvs", "é", "É", "É", "ＦＵＬＬ＠ｗｉｄｔｈ.com", "日本語@例え.jp",
    "😀@emoji.com", "tab\there", "new\nline", "MiXeD CaSe 123", "a" * 5000, "ǅungla", "Ⅷ", "ⅷ", "ꭰ", "Ꭰ",
    "Ᲊ", "Ⱟ", "Ꟁ", "Dž", "ǰ", "ß", "ẞ", "İ", "İ", "ı",
]
def u(*cps):
    """ASCII-only spelling of exotic strings (code points), so the source never holds invisible characters."""
    return "".join(chr(c) for c in cps)


# Final-sigma context, with case-ignorable and (for Unicode 16) UNASSIGNED-in-15.1 neighbours.
BLIND_INPUTS += [
    u(0x391, 0x3A3, 0x27), u(0x391, 0x3A3, 0x2E, 0x391), u(0x391, 0x2E, 0x3A3), u(0x391, 0x3A3, 0x301), u(0x3A3, 0x301),
    u(0x391, 0x3A3, 0x391), u(0x391, 0x3A3, 0x20, 0x391), u(0x391, 0x3A3, 0xAD), u(0x391, 0x3A3, 0x200B),
    u(0x391, 0x3A3, 0x1C89), u(0x1C89, 0x391, 0x3A3), u(0x391, 0x1C89, 0x3A3), u(0x1C89), u(0x1C8A), u(0xA7CE), u(0x10D50),
    u(0x41, 0x1C89, 0x42), u(0x1, 0x41), u(0x41, 0x1, 0x1C89, 0x1, 0x42),
]
rnd = random.Random(20261117)
ALPHABET = "abcXYZ 019@._-ÀÉîõüßΣσςİıǅ日本語😀 　\t\n\u001c​"
BLIND_INPUTS += ["".join(rnd.choice(ALPHABET) for _ in range(rnd.randint(1, 24))) for _ in range(400)]


async def main(out):
    corpus = {"_source": {"crypto_py_in_image_sha256": file_sha256(crypto.__file__), "python": sys.version.split()[0]}, "keks": []}
    for kek in KEKS:
        c = crypto.build_cryptor(settings(kek))       # the REAL production constructor path
        conn = FakeConn()
        entry = {"kek": kek, "orgs": [], "blind": [{"input": s, "hex": c.blind_index(s).hex()} for s in BLIND_INPUTS]}
        for org in ORGS:
            blobs = []
            async def put(text):
                blob = await c.encrypt(conn, org, text)
                blobs.append({"plaintext": text, "blob_hex": blob.hex(), "version": c.peek_version(blob)})
            for t in PLAINTEXTS:
                await put(t)
            old, new = await c.rotate_dek(conn, org)
            assert (old, new) == (1, 2), (old, new)
            c.purge_org(org)   # stands in for the commit hook the fake connection cannot provide
            for t in PLAINTEXTS[:5]:
                await put(t)
            old, new = await c.rotate_dek(conn, org)
            assert (old, new) == (2, 3), (old, new)
            c.purge_org(org)
            for t in PLAINTEXTS[:5]:
                await put(t)
            rows = [{"version": v, "retired": r["retired"], "wrapped_hex": r["wrapped"].hex()} for (o, v), r in sorted(conn.rows.items()) if o == org]
            assert [r["retired"] for r in rows] == [True, True, False], rows
            entry["orgs"].append({"org": org, "rows": rows, "blobs": blobs})
        entry["advisory_lock_keys"] = sorted(set(conn.locks))
        corpus["keks"].append(entry)
    json.dump(corpus, open(out, "w"), ensure_ascii=False, indent=1)
    n_blobs = sum(len(o["blobs"]) for k in corpus["keks"] for o in k["orgs"])
    print(f"python corpus: {len(corpus['keks'])} KEKs, {len(ORGS)} orgs each, {n_blobs} ciphertexts, {len(BLIND_INPUTS)} blind-index inputs each")


asyncio.run(main(sys.argv[1]))
