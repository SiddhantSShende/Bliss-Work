# bliss-internal-auth

Constant-time, fail-closed comparison of the `X-Internal-Token` service-to-service secret.

```rust
use bliss_internal_auth::{matches, HEADER};
if !matches(headers.get(HEADER), &settings.internal_token) { /* 403, in the service's own envelope */ }
```

Each service validates callers against its **own** secret, so one leaked secret opens one service. What is shared is only the comparison: constant time over the bytes, and **fail closed**. An unconfigured (empty) expected secret never means "accept anyone", and an empty/missing provided value is rejected up front. It returns a `bool`, not an HTTP response, so each service keeps its own status code and body.

Verified against the **real Python** `internal_token_matches` and the **real Go** `internalauth.Matches` over 2,324 pairs (empty values, case, whitespace, NUL bytes, combining characters, near-misses, 4 KiB secrets): both legacy implementations agree with each other on every pair, and so does this one (`tests/gen_goldens.sh` regenerates the corpus). Mutation check: a case-insensitive comparison fails the suite.

Lengths are not hidden (`hmac.compare_digest` and Go's `ConstantTimeCompare` also return early on a length mismatch).
