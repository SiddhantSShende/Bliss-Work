# Security Residual Blockers — 2026-12-29

Items that cannot be closed by this session, with the precise action needed.

| # | Blocker | Operator/owner action |
|---|---|---|
| B1 | Nothing is deployed | Approve commit/push and a deploy window; run the normal release. All fixes are inert until then (prod-deploy is single-tag; review with the owner before pushing to `Prod-Sid`, which auto-deploys) |
| B2 | Stateful/edge compose hardening (postgres, redis, kafka, caddy, coturn, livekit, clamav, nats, nginx…) | Maintenance window; recreate containers with the new compose; never start Kafka against an empty volume |
| B3 | Caddy non-root migration | Separate explicit approval; Phase 10 package |
| B4 | `no-new-privileges` on app tier fails with EPERM on this host | Investigate host kernel/seccomp/AppArmor; or accept risk in writing |
| B5 | css-what 6.2.2 / domutils 3.2.2 | Upstream react-native-svg → css-select 7 upgrade |
| B6 | pillow, chrono, ttf-parser advisories w/o fix | Watch upstream; decide on replacement of CAPTCHA font parser |
| B7 | pytest 8.3.4 | Approve pytest-asyncio 1.x migration |
| B8 | Git-history purge of expired load-test JWTs | Approve history rewrite (force-push) or accept |
| B9 | 10,286 dropped AxeBOM findings; 518-file language gap | Uncapped re-scan with real Rust/Kotlin/Swift/C analyzers |
| B10 | ~19.6k un-triaged SAST records | Approve rule tuning (exclude test/docs paths) then triage the residue |
| B11 | Pre-existing failing tests NEW-05, NEW-06 | Dev owner fixes; NEW-06 depends on the deferred billing 0014 decision |
| B12 | Real-tree verification of `noOfficeReaders` test, browser/E2E, load tests, Postgres-dependent Rust tests | Run in CI/staging build host |
| B13 | apt/pip pinning, healthchecks | Owner decision |
| B16 | nginx on 8080 + Caddy upstream `nginx:8080` must go live together; the running nginx will adopt 8080 on any restart while Caddy still targets :80 | Deploy both in one window: reload Caddy and recreate nginx together; run `make` verify step (now port 8080) |
| B14 | **RESOLVED (Phase A correction):** the earlier claim was wrong. ws-gateway inherits `env_file: .env.prod` via `x-svc-defaults`; the resolved prod compose model shows `TB_ENV=production` for ws-gateway, so the guard is live. Nothing to do | — |
| B15 | Phase A reviewer built the postgres image and ran it as uid 70: works on a named volume, fails on a bind mount not owned by uid 70; prod compose uses the stock postgres image, not this Dockerfile. Toolchain image runs as 1000:1000 with no `/cargo` and non-writable `/work` for bare `docker run`. Further disposable-volume testing is engineering work (continuation Phase B), not an owner blocker. Original text: Non-root `USER` in `infra/postgres/Dockerfile` and `rust-services/docker/toolchain.Dockerfile` not built/run this session | Build and start against a copy of the data volume before deploy (apps/web, by contrast, was run) |
