#!/usr/bin/env python3
"""Generate a THROWAWAY Ed25519 keypair for the isolated ws-load stack.

Never point this stack at ./keys (the production signing key). Writes:
  <outdir>/test_private.pem   (0600, never leaves the host, never mounted)
  <outdir>/jwks/.well-known/jwks.json   (public only; served by the `jwks` service)
"""
import base64, json, os, sys
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives import serialization as s

out = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else os.path.expanduser("~/ws-load-test-keys"))
os.makedirs(os.path.join(out, "jwks/.well-known"), exist_ok=True)
priv = Ed25519PrivateKey.generate()
pem = priv.private_bytes(s.Encoding.PEM, s.PrivateFormat.PKCS8, s.NoEncryption())
fd = os.open(os.path.join(out, "test_private.pem"), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
with os.fdopen(fd, "wb") as f:
    f.write(pem)
raw = priv.public_key().public_bytes(s.Encoding.Raw, s.PublicFormat.Raw)
x = base64.urlsafe_b64encode(raw).rstrip(b"=").decode()
jwks = {"keys": [{"kty": "OKP", "crv": "Ed25519", "alg": "EdDSA", "use": "sig", "kid": "ws-load-test-1", "x": x}]}
with open(os.path.join(out, "jwks/.well-known/jwks.json"), "w") as f:
    json.dump(jwks, f)
os.chmod(os.path.join(out, "jwks"), 0o755); os.chmod(os.path.join(out, "jwks/.well-known"), 0o755)
os.chmod(os.path.join(out, "jwks/.well-known/jwks.json"), 0o644)
print("kid=ws-load-test-1 public x=%s" % x)
