# Security Final Risk Register — 2026-12-29 (r2)

No owner has accepted any risk: the ledger contains **0 ACCEPTED_RISK_APPROVED** rows. Everything below is an open or externally-blocked risk, not an accepted one.

| # | Risk | Rating | Why open | Needed |
|---|---|---|---|---|
| R1 | 10,286 unrecoverable AxeBOM findings + no DAST | unknown | scanner cap; no staging | uncapped re-scan, staging DAST |
| R2 | ~20.3k false-positive dispositions rest on scripted per-row checks (triage-agent population sizes, not ledger counts: secrets 6,600; test code 11,471; prod 1,516; re-scan 651 — they do not sum to the 20,330 FALSE_POSITIVE_VERIFIED rows) with independent samples of ~1,300 rows and 0 disagreements | low-medium | not every row read by a person | optional second full review |
| R3 | None of the security fixes is deployed (commit `ca59f85c`, an unrelated domain retirement, is on origin/Prod-Sid; deploy status unchecked); 163 rows FIXED_NOT_TESTED (Android, Rust images, dev compose, Dockerfile chown for Rust, kics rows) | medium | no staging/device | staged deploy + device test |
| R4 | nginx/Caddy 80→8080 transition gap; Caddy still root | medium | needs owner window | maintenance window + rollback plan in Phase B report |
| R5 | messaging-svc migrations 0046/0047 checksum vs prod ledger unknown (NEW-14); a changed applied migration makes the Go migrator refuse to start | high (availability) | prod DB not readable | operator SQL compare before any messaging-svc deploy |
| R6 | NEW-05: late payment after organisation deletion is not ledgered (billing/finance decision) | medium | product decision | owner decision |
| R7 | css-what/domutils/pillow/ttf-parser/chrono advisories (no fix or ESM-only fix) | low | not loaded/reachable | upstream |
| R8 | Expired load-test JWTs in git history | negligible | history rewrite needs approval | approve or accept |
| R9 | Android exported-activity hardening untested on device; F-14 R8 off; F-16 OTA unsigned | medium | no device/certificate | device test, signing cert |
| R10 | Rust ws-gateway `?token=` (F-4) | low | not deployed | WS ticket port |
| R11 | `media_blobs` volume shared read-write with recording egress (profile) | low | design | separate volume or S3 |
| R12 | Host memory: VM restarted under parallel load; no swap; available RAM trending down | operational | host sizing | operator |
| R13 | apt/apk version pinning not done | low | policy | owner |
