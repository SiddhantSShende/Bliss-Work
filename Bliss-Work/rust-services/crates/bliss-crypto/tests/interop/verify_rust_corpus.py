#!/usr/bin/env python3
"""Check a Rust-produced corpus with the REAL crypto.py (run inside the legacy image).

    verify_rust_corpus.py rust_generated.json

Rust-wrapped DEKs are loaded into org_keys rows and every Rust ciphertext is decrypted by
the production Python `Cryptor.decrypt`; Rust blind indexes are compared with Python's.
"""
import asyncio, json, sys
import crypto
from fakeconn import FakeConn, settings

corpus = json.load(open(sys.argv[1]))


async def main():
    checked = bad = 0
    for entry in corpus["keks"]:
        c = crypto.build_cryptor(settings(entry["kek"]))
        for item in entry["blind"]:
            checked += 1
            if c.blind_index(item["input"]).hex() != item["hex"]:
                bad += 1; print("BLIND MISMATCH", repr(item["input"][:30]))
        for org in entry["orgs"]:
            conn = FakeConn({(org["org"], r["version"]): {"wrapped": bytes.fromhex(r["wrapped_hex"]), "retired": r["retired"]} for r in org["rows"]})
            for b in org["blobs"]:
                checked += 1
                blob = bytes.fromhex(b["blob_hex"])
                got = await c.decrypt(conn, org["org"], blob)
                if got != b["plaintext"] or c.peek_version(blob) != b["version"]:
                    bad += 1; print("DECRYPT MISMATCH", org["org"], b["version"])
            # wrong org must be rejected by the real implementation too
            other = "ffffffff-ffff-ffff-ffff-ffffffffffff"
            conn2 = FakeConn({(other, r["version"]): {"wrapped": bytes.fromhex(r["wrapped_hex"]), "retired": r["retired"]} for r in org["rows"]})
            try:
                await c.decrypt(conn2, other, bytes.fromhex(org["blobs"][0]["blob_hex"]))
                bad += 1; print("CROSS-ORG ACCEPTED")
            except crypto.CryptoError:
                pass
    print(f"python verified {checked} Rust-produced items, {bad} mismatches")
    sys.exit(1 if bad else 0)


asyncio.run(main())
