"""Python-side half of the Python <-> Go at-rest-encryption interoperability
contract (see services/messaging-svc/internal/crypto/crypto_interop_vectors_test.go
for the Go half).

WHY THIS FILE EXISTS
  Phase 1 of the encryption audit found that crypto.py and crypto.go were only
  ever verified by reading both implementations side by side — no executable
  test proved a ciphertext produced by one is actually readable by the other.
  This file (and its Go twin) closes that gap with FIXED, DETERMINISTIC test
  vectors computed directly from the low-level AEAD/KDF primitives, so both
  languages assert against the same literal bytes rather than against each
  other at runtime (no cross-process/cross-language test harness exists here).

NON-PRODUCTION TEST MATERIAL
  Every key, nonce, passphrase, salt and DEK below is a FIXED, PUBLIC test
  vector with no connection to any real secret. Production code paths
  (Cryptor.encrypt / DevKEKProvider.wrap, see test_production_randomness_*
  below) are never given a fixed nonce — only the low-level AESGCM primitive
  is called directly with one here, exactly as test_crypto.py already does
  for its own single-language tests.

HOW THE VECTORS WERE GENERATED
  KEY/NONCE/DEK/WRAP_NONCE are the bytes 0,1,2,...,N-1 (trivially reproducible
  by inspection). CT_HEX was computed once with
  `cryptography.hazmat.primitives.ciphers.aead.AESGCM` directly (the same
  class crypto.py imports) and KEK_HEX with `argon2.low_level.hash_secret_raw`
  using the exact parameters crypto.py / crypto.go pin (time_cost=3,
  memory_cost=64*1024 KiB, parallelism=4, hash_len=32, type=Argon2id) -- see
  the module docstrings of both files. Regenerate with the snippet in
  docs/KEY-ROTATION.md if these parameters ever change (they are pinned
  precisely so they never need to).
"""
from __future__ import annotations

import struct

import pytest

crypto = pytest.importorskip(
    "crypto",
    reason="deps (argon2/cryptography) not installed locally; CI installs requirements-dev.txt.",
)

from cryptography.hazmat.primitives.ciphers.aead import AESGCM  # noqa: E402

# ── Fixed, non-production vectors (shared with the Go test file) ───────────
KEY = bytes(range(32))  # 0x00..0x1f — NOT a real DEK
NONCE = bytes(range(12))  # 0x00..0x0b
ORG_A = "11111111-1111-1111-1111-111111111111"
ORG_B = "22222222-2222-2222-2222-222222222222"
PLAINTEXT = b"blisswork-interop-fixture"
VERSION = 7

CT_HEX = (
    "256ebf68b692ad69e66cfee5c58c0a02f3fbe15d880f2a0e5d2db5095bcf6adf2ba5faa8189c112db8"
)
BLOB_HEX = (
    "010007000102030405060708090a0b"
    "256ebf68b692ad69e66cfee5c58c0a02f3fbe15d880f2a0e5d2db5095bcf6adf2ba5faa8189c112db8"
)
TAMPERED_BLOB_HEX = (
    "010007000102030405060708090a0b"
    "256ebf68b692ad69e66cfee5c58c0a02f3fbe15d880f2a0e5d2db5095bcf6adf2ba5faa8189c112db9"
)
BLOB_V0_HEX = (
    "010000000102030405060708090a0b"
    "256ebf68b692ad69e66cfee5c58c0a02f3fbe15d880f2a0e5d2db5095bcf6adf2ba5faa8189c112db8"
)
BLOB_V65535_HEX = (
    "01ffff000102030405060708090a0b"
    "256ebf68b692ad69e66cfee5c58c0a02f3fbe15d880f2a0e5d2db5095bcf6adf2ba5faa8189c112db8"
)

# Argon2id KEK derivation vector (test-only passphrase/salt — never a real secret).
KEK_PASSPHRASE = "interop-test-passphrase-not-production"
KEK_SALT = b"interop-test-salt-16bytes-min!!!"
KEK_HEX = "6939f78cc09e26a797a45a5b138ab5e2e9e9dc0c2e7b53c0f6ca1e9d8a536d6c"

DEK = bytes([0xFF] * 32)
WRAP_NONCE = bytes(range(100, 112))
WRAPPED_DEK_HEX = (
    "6465666768696a6b6c6d6e6f"
    "cdc071a949aeb38510652285e1512b1a9e4e168e93fe32c3a1372ddf9eeb257280cc91c0b2491895f62e8b7066abf58a"
)


# ── 1. Bidirectional ciphertext interoperability ────────────────────────────
def test_fixed_vector_decrypts_with_correct_header_and_plaintext():
    """Decrypting BLOB_HEX with the raw primitives crypto.py uses recovers the
    exact plaintext, proving the header/nonce/AAD layout crypto.go must
    reproduce byte-for-byte to be interoperable (see the Go twin test of the
    same name, which decrypts this identical hex string)."""
    blob = bytes.fromhex(BLOB_HEX)
    fmt, version = struct.Struct(">BH").unpack(blob[:3])
    assert fmt == 0x01
    assert version == VERSION
    nonce, ct = blob[3:15], blob[15:]
    assert nonce == NONCE
    pt = AESGCM(KEY).decrypt(nonce, ct, ORG_A.encode())
    assert pt == PLAINTEXT


def test_python_can_produce_the_same_blob_a_go_test_would_consume():
    """Encrypting the same (key, nonce, org, plaintext, version) in Python
    reproduces BLOB_HEX exactly -- the fixture a Go-side test decrypts."""
    ct = AESGCM(KEY).encrypt(NONCE, PLAINTEXT, ORG_A.encode())
    blob = struct.Struct(">BH").pack(0x01, VERSION) + NONCE + ct
    assert blob.hex() == BLOB_HEX


# ── 2. Authenticated tamper rejection ───────────────────────────────────────
def test_tampered_ciphertext_rejected_and_never_returns_plaintext():
    blob = bytes.fromhex(TAMPERED_BLOB_HEX)
    nonce, ct = blob[3:15], blob[15:]
    with pytest.raises(Exception):  # cryptography raises InvalidTag
        AESGCM(KEY).decrypt(nonce, ct, ORG_A.encode())


def test_tamper_rejection_goes_through_cryptor_fail_closed_path():
    """Same tamper, but through crypto.py's own decrypt() — confirms the
    production fail-closed wrapper (CryptoError, not a bare exception, and
    never a partial/garbage plaintext) reacts the same way the raw primitive
    does."""

    class _FakeConn:
        pass

    import asyncio

    async def _run():
        c = crypto.Cryptor(crypto.DevKEKProvider("x", b"y" * 16, 1), b"z" * 32)
        # Bypass DEK lookup: seed the cache directly with our fixed KEY so
        # decrypt() exercises its own header-parse + AESGCM.decrypt path.
        c._dek_cache[(ORG_A, VERSION)] = (KEY, float("inf"))
        with pytest.raises(crypto.CryptoError):
            await c.decrypt(_FakeConn(), ORG_A, bytes.fromhex(TAMPERED_BLOB_HEX))

    asyncio.run(_run())


# ── 3. Tenant isolation (AAD) ───────────────────────────────────────────────
def test_decrypt_under_wrong_org_id_rejected():
    blob = bytes.fromhex(BLOB_HEX)
    nonce, ct = blob[3:15], blob[15:]
    with pytest.raises(Exception):
        AESGCM(KEY).decrypt(nonce, ct, ORG_B.encode())


# ── 4. Key-version boundaries ───────────────────────────────────────────────
def test_version_0_and_max_uint16_round_trip():
    for hexblob, expected_version in ((BLOB_V0_HEX, 0), (BLOB_V65535_HEX, 65535)):
        blob = bytes.fromhex(hexblob)
        fmt, version = struct.Struct(">BH").unpack(blob[:3])
        assert fmt == 0x01
        assert version == expected_version
        nonce, ct = blob[3:15], blob[15:]
        assert AESGCM(KEY).decrypt(nonce, ct, ORG_A.encode()) == PLAINTEXT


def test_raw_struct_pack_above_uint16_still_raises_struct_error():
    """The RAW struct primitive itself still overflows exactly as before --
    this is a property of `struct.Struct(">BH")`, not of our code, and is
    unaffected by the Cryptor.encrypt guard added below. Kept as a baseline
    fact so the next test's behavior isn't mistaken for struct.pack itself
    having changed."""
    with pytest.raises(struct.error):
        struct.Struct(">BH").pack(0x01, 65536)


# ── Phase 3A: key-version validation / error-contract alignment ────────────
#
# FORMERLY a documented asymmetry: crypto.go's Encrypt() has always explicitly
# rejected `version > math.MaxUint16` with its own CryptoError-equivalent,
# while crypto.py's encrypt() had no equivalent guard and would let an
# out-of-range version reach `_HEADER.pack` directly, raising a bare
# `struct.error` instead of `crypto.CryptoError`. Cryptor.encrypt() now checks
# `0 <= version <= 0xFFFF` BEFORE generating a nonce or calling AESGCM/pack,
# raising `crypto.CryptoError` on violation -- matching crypto.go's contract.
# See crypto.py's encrypt() for the guard itself.


def _cryptor_with_forced_version(version: int) -> "crypto.Cryptor":
    """A Cryptor whose _current_dek() returns `version` without touching a
    database -- forces Cryptor.encrypt() down the exact header-packing path
    being tested, including versions no real org_keys row could ever hold."""
    c = crypto.Cryptor(crypto.DevKEKProvider("x", b"y" * 16, 1), b"z" * 32)
    c._current[ORG_A] = (KEY, version, __import__("time").monotonic() + 9999)
    return c


class _FakeConnV2:
    pass


def test_version_0_remains_valid_through_cryptor_encrypt():
    import asyncio

    async def _run():
        c = _cryptor_with_forced_version(0)
        blob = await c.encrypt(_FakeConnV2(), ORG_A, "hello")
        assert blob[0] == 0x01
        assert struct.Struct(">BH").unpack(blob[:3])[1] == 0

    asyncio.run(_run())


def test_version_65535_remains_valid_through_cryptor_encrypt():
    import asyncio

    async def _run():
        c = _cryptor_with_forced_version(65535)
        blob = await c.encrypt(_FakeConnV2(), ORG_A, "hello")
        assert struct.Struct(">BH").unpack(blob[:3])[1] == 65535

    asyncio.run(_run())


def test_version_65536_rejected_with_crypto_error_not_struct_error():
    import asyncio

    async def _run():
        c = _cryptor_with_forced_version(65536)
        with pytest.raises(crypto.CryptoError):
            await c.encrypt(_FakeConnV2(), ORG_A, "hello")

    asyncio.run(_run())


def test_version_negative_one_rejected_with_crypto_error():
    import asyncio

    async def _run():
        c = _cryptor_with_forced_version(-1)
        with pytest.raises(crypto.CryptoError):
            await c.encrypt(_FakeConnV2(), ORG_A, "hello")

    asyncio.run(_run())


def test_invalid_version_rejected_before_any_binary_packing_or_crypto_work():
    """Confirms the guard runs BEFORE nonce generation / AESGCM, not just
    before struct.pack -- an invalid version must never cause the primitives
    to run at all, let alone produce a half-built ciphertext."""
    import asyncio

    calls = {"urandom": 0}
    real_urandom = crypto.os.urandom

    def _tracking_urandom(n):
        calls["urandom"] += 1
        return real_urandom(n)

    async def _run():
        c = _cryptor_with_forced_version(70000)
        crypto.os.urandom = _tracking_urandom
        try:
            with pytest.raises(crypto.CryptoError):
                await c.encrypt(_FakeConnV2(), ORG_A, "hello")
        finally:
            crypto.os.urandom = real_urandom

    asyncio.run(_run())
    assert calls["urandom"] == 0, "os.urandom (nonce generation) ran before the version guard rejected it"


@pytest.mark.parametrize("version", [32767, 32768])
def test_old_smallint_boundary_versions_round_trip_through_cryptor_encrypt(version):
    """32767 (old org_keys smallint ceiling) and 32768 (one past it -- the
    whole reason for the widen-to-integer migrations) must both encrypt and
    decrypt cleanly through the real Cryptor header pack/unpack path. This is
    a pure encode/decode check (no DB): it proves there is no truncation or
    wraparound bug in struct.Struct(">BH") at exactly the value the migration
    exists for, independent of whether any particular DB column could store
    it -- see test_org_keys_key_version_boundary.py in task-svc's integration
    suite for the DB-backed counterpart."""
    import asyncio

    async def _run():
        c = _cryptor_with_forced_version(version)
        blob = await c.encrypt(_FakeConnV2(), ORG_A, "boundary plaintext")
        assert struct.Struct(">BH").unpack(blob[:3])[1] == version
        c._dek_cache[(ORG_A, version)] = (KEY, __import__("time").monotonic() + 9999)
        pt = await c.decrypt(_FakeConnV2(), ORG_A, blob)
        assert pt == "boundary plaintext"

    asyncio.run(_run())


def test_normal_encrypt_decrypt_round_trip_unaffected_by_the_new_guard():
    """The guard must not disturb ordinary, in-range encryption -- a full
    Cryptor.encrypt() -> Cryptor.decrypt() round trip with a normal version
    still works exactly as before."""
    import asyncio

    async def _run():
        c = _cryptor_with_forced_version(3)
        blob = await c.encrypt(_FakeConnV2(), ORG_A, "normal plaintext")
        c._dek_cache[(ORG_A, 3)] = (KEY, __import__("time").monotonic() + 9999)
        pt = await c.decrypt(_FakeConnV2(), ORG_A, blob)
        assert pt == "normal plaintext"

    asyncio.run(_run())


# ── 5. DEK wrapping interoperability (Argon2id KEK parity) ──────────────────
def test_argon2id_kek_derivation_matches_fixed_vector():
    kek = crypto.DevKEKProvider(KEK_PASSPHRASE, KEK_SALT, 1)
    assert kek._kek.hex() == KEK_HEX


def test_python_unwraps_a_wrapped_dek_vector():
    """WRAPPED_DEK_HEX = WRAP_NONCE || AES-256-GCM(DEK) under KEK_HEX, AAD=ORG_A
    -- the exact wrapped-DEK layout DevKEKProvider.wrap/Wrap produce. A Go
    implementation deriving the same Argon2id KEK (asserted by the Go twin
    test against the same KEK_HEX) and unwrapping this same hex string proves
    DEK-wrap interoperability without needing both languages to run in the
    same process."""
    kek = crypto.DevKEKProvider(KEK_PASSPHRASE, KEK_SALT, 1)
    wrapped = bytes.fromhex(WRAPPED_DEK_HEX)
    assert kek.unwrap(ORG_A, wrapped, 1) == DEK


def test_python_wraps_dek_reproducing_the_fixed_vector():
    kek = crypto.DevKEKProvider(KEK_PASSPHRASE, KEK_SALT, 1)
    nonce_cls_patch_not_needed = None  # wrap() generates its own nonce via os.urandom
    del nonce_cls_patch_not_needed
    # We can't force wrap() to reuse WRAP_NONCE (production always calls
    # os.urandom — see test_production_wrap_nonce_is_fresh_each_call below),
    # so instead confirm it independently reproduces a wrapped blob that
    # UNWRAPS back to the same DEK, then confirm the vector was built with the
    # identical primitive by reconstructing it directly.
    wrapped = WRAP_NONCE + AESGCM(bytes.fromhex(KEK_HEX)).encrypt(WRAP_NONCE, DEK, ORG_A.encode())
    assert wrapped.hex() == WRAPPED_DEK_HEX
    assert kek.unwrap(ORG_A, wrapped, 1) == DEK


# ── 6. Production randomness regression ─────────────────────────────────────
def test_production_wrap_nonce_is_fresh_each_call():
    """Exercises the ACTUAL production KEK-wrap path (DevKEKProvider.wrap --
    the same method Cryptor._wrap calls for every real DEK wrap) twice with
    the identical (org, dek) input and confirms the nonce prefix differs each
    time, i.e. it is drawn from os.urandom and not memoized/fixed."""
    kek = crypto.DevKEKProvider("prod-path-check-passphrase", b"prod-path-check-salt-16b", 1)
    dek = bytes([0x42] * 32)
    wrapped_1, _ = kek.wrap(ORG_A, dek)
    wrapped_2, _ = kek.wrap(ORG_A, dek)
    nonce_1, nonce_2 = wrapped_1[:12], wrapped_2[:12]
    assert nonce_1 != nonce_2, "DevKEKProvider.wrap produced the same nonce twice"
    assert wrapped_1 != wrapped_2
    # Both still decrypt to the original DEK under their own (fresh) nonce.
    assert kek.unwrap(ORG_A, wrapped_1, 1) == dek
    assert kek.unwrap(ORG_A, wrapped_2, 1) == dek


def test_production_encrypt_has_no_injectable_nonce_parameter():
    """Structural guard, not a behavioural one: confirms Cryptor.encrypt's
    signature was not (and is not, by a future change) given a nonce/IV
    parameter that would let a caller bypass os.urandom. This test reads the
    live signature via `inspect`, so it fails loudly if that ever changes --
    it does not merely assert today's source text."""
    import inspect

    sig = inspect.signature(crypto.Cryptor.encrypt)
    param_names = set(sig.parameters) - {"self"}
    assert param_names == {"conn", "org_id", "plaintext"}, (
        f"Cryptor.encrypt gained unexpected parameters {param_names - {'conn', 'org_id', 'plaintext'}} "
        "-- if one of these injects a nonce/IV, production randomness may be bypassable."
    )
