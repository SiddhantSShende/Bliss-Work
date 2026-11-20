# Dual-domain verification

**Audience:** whoever must prove both domains run the same release.
**Purpose:** what `release-status` checks, how to read it, and what has and has not been verified so far.
**Last verified:** 2026-11-20.

## The checks (per domain, HTTPS only, read-only)

| Check | Request | Passes when |
|---|---|---|
| Edge | `GET /healthz` | body is exactly `ok` (served by Caddy) |
| TLS | handshake to `<domain>:443` | certificate readable, at least 7 days left |
| Web release | `GET /api/system/version` | JSON `version` equals the release tag. The document is `version.json` baked into the web image: `{"application":"BlissWork","version":"<tag>","commit":"<sha>"}`. It is public and carries no infrastructure detail. |
| Backends | `GET /api/<svc>/healthz` for auth, tasks, messaging, notifications, integrations, telemetry, sticky | each reports `version` equal to the tag. They already did before this work. |
| Authentication | `GET /.well-known/jwks.json` | contains a key set |
| WebSocket | unauthenticated upgrade to `/ws` | the gateway answers 101/400/401/403 (a 404 or 502 means it is not routed) |

Not checked over the public edge: database, Redis and Kafka health (not exposed), browser console errors, and login with real credentials. Use `make prod-smoke` on each host for the browser check, and `docker compose ps` for dependencies.

Release identity: `version` is the release tag, `commit` is the short commit. A domain is **synchronized** when all its checks pass and every domain reports the same release. The summary line is `SYNCHRONIZED` or `OUT OF SYNC`; `release-status` exits non-zero on the latter.

## Reading a failure

- `no version endpoint — old release?` — that domain runs an image from before this change.
- `MISMATCH <x> (want <tag>)` — that component runs another release.
- `edge /healthz FAIL (curl: (35) TLS connect error)` — the domain could not be reached over TLS from where you ran the command. This is what the VPS sees for `app.blissworknetwork.com` today.

## What was verified in this change (2026-11-20)

Verified for real:
- Origin-relative URL resolution: 9 unit tests pass. `tsc --noEmit` is clean. A production-mode Vite build into a scratch directory contains **no** `blissworknetwork.com` / `rnrtechs.com` URL.
- nginx serves `/version.json` (200, `application/json`, `no-store`; 404 when absent, never the SPA shell). Caddy rewrites `/api/system/version` to it (tested with the real Caddy image). Both Caddyfiles and `nginx -t` validate.
- `release-status` against the live `communication.rnrtechs.com`: edge, TLS (76 days), all seven backend versions (`627ab5b2`), JWKS and the websocket route pass; `/api/system/version` correctly **fails** because production is not yet running this change.
- Release logic against a local HTTPS stand-in for two domains: synchronized, partial (stale follower), failed gate (follower skipped), deploy "succeeds" but verification fails, alert hook, refusal of an unknown tag, the live rollback tag and a dirty tree, and `status.json` content.
- Export/import: image ID identical after a round trip; a tampered bundle and a wrong-ID image are refused.
- `docker compose` config validates with the registry overlay; `make -n` of every changed target passes `bash -n`; existing `prod-*` recipes differ from before only by the added functions and the `PRELOADED` branch.

**Not** verified:
- Any real deploy, in either mode, and the on-host `docker build` of the web image: this host's Docker daemon cannot currently resolve DNS (audit R9), so the image build could not be run here.
- `ssh` transport (no second host), `prod-rollback ROLLBACK_TAG` against production, and anything on `app.blissworknetwork.com` or `192.168.30.200`.
- A real browser against the new bundle (no console-error check), real login, and a real websocket session.
- Whether the two domains share a database.

Acceptance criteria that therefore remain open: both domains on the same commit, both version endpoints reporting the same release, no critical console or backend errors, and a tested rollback.
