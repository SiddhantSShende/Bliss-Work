# Dual-domain operations

**Audience:** the operator releasing and checking BlissWork on both domains.
**Purpose:** the day-to-day commands, and what to do when a domain is behind.
**Last verified:** 2026-11-20 (commands rehearsed locally, not against production).

All commands run from `Bliss-Work/` on the **builder host** (the VPS).

## Release to both domains

```bash
git checkout Prod-Sid && git pull --ff-only      # a clean tree on the approved commit
make prod-fetch
make release-build                               # builds every image once; writes the manifest
make release-sync DRY_RUN=1                      # optional: show the plan
make release-sync                                # deploy + verify every target
```

With `RELEASE_MODE=sync` (GitHub repository variable) the same sequence runs automatically after CI passes on `Prod-Sid`.

`release-sync` exits non-zero unless **every** domain is verified on the release, and writes `.deploy/releases/<tag>/status.json`.

## Is everything in sync?

```bash
make release-status                       # every domain must report the same release as the first
make release-status RELEASE_TAG=<tag>     # every domain must report exactly <tag>
```

Read-only; it only makes HTTPS requests. It prints one block per domain and ends with `SYNCHRONIZED` or `OUT OF SYNC`.

The status report you asked for (domain, release, commit, health, sync state) is that output plus `status.json`; the image digests are in `.deploy/releases/<tag>/manifest.txt` (the builder's IDs) and, per host, `docker ps --format '{{.Names}} {{.Image}}'`. A web dashboard was not built: none existed to extend.

## The second domain is a `manual` target

`app.blissworknetwork.com` is behind HAProxy and a LAN host this VPS cannot reach, so `release-sync` cannot deploy there. It will write a bundle and say so. Then:

```bash
# on the VPS: bundle is .deploy/releases/<tag>/ (images.tar.gz, manifest.txt, SHA256SUMS)
scp -r .deploy/releases/<tag> <user>@<host>:/tmp/bliss-release-<tag>

# on the app host, in its Bliss-Work checkout (branch Prod-Sid, clean):
make release-import BUNDLE=/tmp/bliss-release-<tag>     # checks SHA-256, loads, checks image IDs vs manifest
make prod-fetch
make prod-deploy PRELOADED=1 IMAGE_TAG=<tag>
```

Then, on the VPS, `make release-sync` (or `release-status RELEASE_TAG=<tag>`) **verifies** it over HTTPS and records it. If the VPS cannot reach the app domain over HTTPS (it currently resets TLS from this host), run the status command from any machine that can: it needs only `make`, `curl`, `openssl` and `python3`.

When a route to the host exists, change its line in `infra/deploy/targets.conf` to `app|app.blissworknetwork.com|ssh|<user>@<host>:/path/to/Bliss-Work|follower`.

## When one domain is behind

1. `make release-status` shows which one and which checks fail.
2. MISMATCH on `/api/system/version` only: the web image differs. MISMATCH on `/api/<svc>`: that backend runs another image tag.
3. Re-run `make release-sync` for the same tag. It **resumes**: a target that already verifies on the release is left alone, and only the laggards are deployed (or, for a `manual` target, a bundle and the commands are printed again).
4. If it cannot be brought forward, roll the other domain back so both are on the previous release (`dual-domain-rollback.md`).

## Environment configuration

The images are identical; the environment is per host and must stay separate: `.env`, `.env.prod`, certificates, signing keys, Postgres TLS files. Never copy `.env.prod` between hosts.

Per host, set `WEB_ORIGIN` and `PUBLIC_BASE_URL` to **that host's own** browser-facing domain, because auth-svc's CSRF guard accepts exactly one origin. Set every `VITE_*` to an origin-relative value (see `.env.prod.example`).

## Things this does not do

- It does not copy or synchronise databases or customer data.
- It does not change DNS, HAProxy, OPNsense, firewalls, TLS or any other VM.
- It does not run a migration itself; services migrate at startup (`dual-domain-cicd.md`).
