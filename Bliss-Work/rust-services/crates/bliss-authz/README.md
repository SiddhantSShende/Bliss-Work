# bliss-authz

Rejects tokens older than the holder's latest role/standing change, for every service that verifies auth-svc JWTs. Port of `services/shared/authz_version` (Python); Go twin `services/shared/authzver`.

auth-svc stamps a monotonically increasing `authz_version` into each token (`av` claim) and publishes the current value to Redis. `AuthzGuard::check(claims, method)` compares them in one `MGET` (sentinel `authz:ready`, `authz:v:{sub}`, `orgsusp:{org}`):

```
av older than Redis / av missing                 -> 401 stale_authorization
organization flagged (unless allow_admins+admin) -> 403 organization_suspended
Redis down / sentinel missing / corrupt version  -> 503 for org_admin or any non-GET/HEAD/OPTIONS (FAIL CLOSED)
                                                    allowed (counted degraded_allow_*) for a member's read
super_admin                                      -> passed through
```

A missing key means "unchanged" **only while the sentinel is present**, so a flushed Redis can never silently re-validate a revoked token. The metric result strings are matched by alert regexes and are exactly the legacy ones (`ok`, `stale`, `missing_av`, `org_suspended`, `fail_closed_*`, `degraded_allow_*`, `org_flag_unavailable`).

## Verified against the real Python guard

`tests/gen_goldens.sh` runs the **actual** `authz_version.AuthzGuard` against a real Redis over **5,336 generated cases** (roles × `av` × method × sub × org × sentinel × version × org flag × `allow_admins` × Redis up/down) and records outcome class, status, code, reason **and the `authz_check_total` counters**. `tests/run-live-tests.sh` replays all of them against a real Redis: **0 differences** apart from one pinned class. The test found a real bug in the port (`av: 0` was accepted). Five mutations (strictness ignoring the method, a trusted missing sentinel, `<=` for staleness, a wrong default org key, `allow_admins` admitting every role) are each caught.

## Deliberate differences

1. **Fail-fast window (needs owner confirmation).** After a Redis failure the guard answers "degraded" for 1 s without calling Redis. Python **re-arms the window on every rejected call**, so under steady traffic Redis is never probed again and strict callers keep getting 503 after Redis has recovered. The Go twin does not re-arm. `FailFastPolicy::ProbeAfterWindow` (Go; the default) and `RearmOnReject` (Python) are both implemented and both tested; the Python behaviour is reproduced exactly (`python_fail_fast_sequences_are_reproduced_exactly_by_the_rearm_policy`). The default never admits a request Python would refuse.
2. A numeric/boolean `roles` claim makes Python raise `TypeError` (an unhandled 500); Rust refuses it as 503 `invalid_roles`. auth-svc only issues a list.
3. A version in Redis written with non-ASCII digits (which Python's `int()` accepts) is treated as corrupt. auth-svc writes ASCII decimal.
4. `av` as an integral float (`2.0`): Python rejects it (so does this); the Go twin accepts it. Python is the service being replaced.
