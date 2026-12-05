"""One-shot generator for the WS ticket envelope known-answer vector.
Deterministic: fixed key, nonce, ticket, plaintext. Uses `cryptography`'s AESGCM
(an independent implementation from Go's crypto/cipher and Rust's ring).
Prints JSON; touches nothing else."""
import base64, hashlib, json
from cryptography.hazmat.primitives.ciphers.aead import AESGCM

def b64u(b): return base64.urlsafe_b64encode(b).rstrip(b"=").decode()

key = bytes(range(0x00, 0x20))                      # 32 bytes
kid = "k1"
ticket_bytes = bytes(range(0x20, 0x40))             # 32 bytes
ticket = b64u(ticket_bytes)                         # 43 chars
assert len(ticket) == 43
digest = hashlib.sha256(ticket.encode("ascii")).hexdigest()
redis_key = "wsticket:" + digest
nonce = bytes(range(0x40, 0x4C))                    # 12 bytes
record = {
    "v": 1, "purpose": "ws",
    "jwt": "header.payload.signature",
    "sub": "user-1", "org": "org-1", "sid": "sid-1",
    "origin": "https://app.example.test", "iat": 1700000000,
}
plaintext = json.dumps(record, separators=(",", ":")).encode()
aad = f"wsticket|v1|{kid}|{digest}".encode("ascii")
ct_and_tag = AESGCM(key).encrypt(nonce, plaintext, aad)
envelope = f"v1.{kid}.{b64u(nonce)}.{b64u(ct_and_tag)}"
# round trip
assert AESGCM(key).decrypt(nonce, ct_and_tag, aad) == plaintext
print(json.dumps({
    "key_hex": key.hex(), "kid": kid, "ticket": ticket,
    "ticket_sha256_hex": digest, "redis_key": redis_key,
    "nonce_hex": nonce.hex(), "plaintext": plaintext.decode(),
    "aad": aad.decode(), "ciphertext_and_tag_hex": ct_and_tag.hex(),
    "envelope": envelope,
}, indent=2))
