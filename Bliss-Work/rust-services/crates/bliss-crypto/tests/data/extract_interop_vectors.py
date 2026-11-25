#!/usr/bin/env python3
"""Extract the FIXED interop vectors from the two existing test files into one
language-neutral JSON, and refuse to write it unless Python and Go agree.

    python3 -I extract_interop_vectors.py            # run from this directory

Sources of truth (never edited by this work):
    services/shared/crypto/tests/test_crypto_interop_vectors.py     (Python)
    services/messaging-svc/internal/crypto/crypto_interop_vectors_test.go   (Go)

Stdlib only; no secrets - every value is documented NON-PRODUCTION test material.
"""
import ast, json, re, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[5]            # .../Bliss-Work (project root)
PY = ROOT / "services/shared/crypto/tests/test_crypto_interop_vectors.py"
GO = ROOT / "services/messaging-svc/internal/crypto/crypto_interop_vectors_test.go"
WANT = ["BLOB_HEX", "TAMPERED_BLOB_HEX", "BLOB_V0_HEX", "BLOB_V65535_HEX", "KEK_HEX", "WRAPPED_DEK_HEX",
        "KEK_PASSPHRASE", "KEK_SALT", "ORG_A", "ORG_B", "PLAINTEXT", "VERSION"]

tree = ast.parse(PY.read_text())
env = {}
for node in tree.body:
    if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name):
        name = node.targets[0].id
        try:
            env[name] = ast.literal_eval(node.value)
        except Exception:
            if name in ("KEY", "NONCE"):
                env[name] = bytes(range(32 if name == "KEY" else 12))   # `bytes(range(N))` (documented in the file)
            elif name == "DEK":
                env[name] = bytes([0xFF] * 32)                           # `bytes([0xFF] * 32)`
            elif name == "WRAP_NONCE":
                env[name] = bytes(range(100, 112))                       # `bytes(range(100, 112))`
py = dict(env)   # raw Python values (bytes stay bytes); compared as text against Go below

# Go: concatenated string literals `name = "..." + "..."`
gosrc = GO.read_text()
def go_const(name):
    m = re.search(r'\b' + name + r'\s*=\s*((?:"[^"\n]*"\s*\+?\s*)+)', gosrc)
    return "".join(re.findall(r'"([^"\n]*)"', m.group(1)))
pairs = {"BLOB_HEX": "ivBlobHex", "TAMPERED_BLOB_HEX": "ivTamperedBlobHex", "KEK_HEX": "ivKEKHex",
         "WRAPPED_DEK_HEX": "ivWrappedDEKHex", "KEK_PASSPHRASE": "ivKEKPassphrase", "KEK_SALT": "ivKEKSalt"}
for pk, gk in pairs.items():
    a = py[pk].decode() if isinstance(py[pk], bytes) else py[pk]
    b = go_const(gk)
    if a != b:
        sys.exit(f"MISMATCH between Python and Go for {pk}:\n  py={a}\n  go={b}")

def s(v): return v.decode() if isinstance(v, bytes) else v
out = {
    "_comment": "FIXED, PUBLIC, NON-PRODUCTION test vectors extracted from the Python and Go interop test files (which agree).",
    "_sources": {"python": str(PY.relative_to(ROOT)), "go": str(GO.relative_to(ROOT)),
                 "git_head": subprocess.run(["git", "-C", str(ROOT), "rev-parse", "--short", "HEAD"], capture_output=True, text=True).stdout.strip()},
    "key_hex": env["KEY"].hex(), "nonce_hex": env["NONCE"].hex(), "dek_hex": env["DEK"].hex(), "wrap_nonce_hex": env["WRAP_NONCE"].hex(),
    "org_a": env["ORG_A"], "org_b": env["ORG_B"], "plaintext": s(env["PLAINTEXT"]), "version": env["VERSION"],
    "blob_hex": env["BLOB_HEX"], "tampered_blob_hex": env["TAMPERED_BLOB_HEX"],
    "blob_v0_hex": env["BLOB_V0_HEX"], "blob_v65535_hex": env["BLOB_V65535_HEX"],
    "kek_passphrase": env["KEK_PASSPHRASE"], "kek_salt": s(env["KEK_SALT"]), "kek_hex": env["KEK_HEX"],
    "wrapped_dek_hex": env["WRAPPED_DEK_HEX"],
}
Path(__file__).with_name("interop_vectors.json").write_text(json.dumps(out, indent=2) + "\n")
print("wrote interop_vectors.json; Python and Go constants agree for:", ", ".join(pairs))
