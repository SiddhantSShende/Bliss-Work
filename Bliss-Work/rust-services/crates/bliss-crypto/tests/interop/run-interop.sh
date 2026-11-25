#!/usr/bin/env bash
# Prove bliss-crypto interoperates, in BOTH directions, with the REAL Python implementation
# that is deployed (the shared `crypto.py` inside the legacy auth-svc image) - not merely
# with constants copied from its tests.
#
#   crates/bliss-crypto/tests/interop/run-interop.sh
#
# 1. check the image's crypto.py is byte-identical to the repo's
# 2. Python  -> corpus   (real Cryptor: key creation, 2 rotations, encrypt; blind indexes)
# 3. Python  -> Unicode reference (every code point) + the pinned unassigned ranges
# 4. Rust    consumes the Python corpus (cargo test)
# 5. Rust    -> corpus   (cargo test -- --ignored emit_rust_corpus)
# 6. Python  verifies the Rust corpus with the real Cryptor.decrypt
# All containers are throwaway, network-less, and see no secrets (every key is test material).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."          # crates/bliss-crypto
CRATE="$PWD"; RS="$(cd ../.. && pwd)"; PROJECT="$(cd "$RS/.." && pwd)"
IMG="${LEGACY_IMAGE:-task-board/auth-svc:63ecf26b}"
PY=(docker run --rm --network none --user "$(id -u):$(id -g)" --memory 1g --pids-limit 256 -e HOME=/tmp --entrypoint python)

echo "== 1. image crypto.py == repo crypto.py"
repo=$(sha256sum "$PROJECT/services/shared/crypto/crypto.py" | cut -d' ' -f1)
img=$(docker run --rm --network none --entrypoint sha256sum "$IMG" /opt/venv/lib/python3.13/site-packages/crypto.py | cut -d' ' -f1)
[ "$repo" = "$img" ] && echo "identical ($repo)" || { echo "DIFFERENT: repo $repo vs image $img" >&2; exit 1; }

echo "== 2/3. Python generates"
"${PY[@]}" -v "$CRATE/tests/interop:/interop:ro" -v "$CRATE/tests/data:/out" -w /interop "$IMG" gen_python_corpus.py /out/python_generated.json 2>&1 | grep -v Deprecat
"${PY[@]}" -v "$CRATE/tests/interop:/interop:ro" -v "$CRATE:/crate" -w /interop "$IMG" gen_python_unicode.py /crate/tests/data 2>&1 | grep -v Deprecat

echo "== 4. Rust consumes Python's output"
"$RS/tools/dev/cargo.sh" test -p bliss-crypto --test python_interop --test interop_vectors 2>&1 | grep -E 'test result|FAILED|panicked'

echo "== 5. Rust generates"
"$RS/tools/dev/cargo.sh" test -p bliss-crypto --test emit_rust_corpus -- --ignored 2>&1 | grep -E 'test result|FAILED|panicked'

echo "== 6. Python verifies Rust's output with the production Cryptor"
"${PY[@]}" -v "$CRATE/tests/interop:/interop:ro" -v "$CRATE/tests/data:/data:ro" -w /interop "$IMG" verify_rust_corpus.py /data/rust_generated.json 2>&1 | grep -v Deprecat
