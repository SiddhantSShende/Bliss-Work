# doc-converter — Python → Rust migration report

**Status: `PARITY_VALIDATED` in an isolated environment. The per-service migration gate is NOT closed** — two rows are partial (§18) and nothing has been shadow-validated, deployed or cut over. The Python service is untouched and remains the production implementation.

Evidence files: [`evidence/doc-converter/`](evidence/doc-converter/). Everything below was executed on 2026-11-17 on the build host, inside throwaway containers on an `internal: true` network; the running production stack was not contacted.

## 1. Existing implementation overview

`services/doc-converter` (Python 3.13, stdlib `http.server`, 580 production lines, no third-party packages): the Office Document Sandbox — the only place in BlissWork that opens a DOC/DOCX/XLS/XLSX/PPT/PPTX. It shells out to LibreOffice headless (`soffice`, pinned import filter, hardened per-job profile, `prlimit`, process-group kill) and returns a PDF, or a JSON of sheet cell text, or a closed error code. No database, Kafka, Redis, JWT, outbox, consumers or scheduled jobs. Callers: `messaging-svc` (Go, attachment previews) and `auth-svc` (Python, bulk-invite spreadsheets), both over the internal-only `converter` network.

Surface: `POST /convert?kind=<doc|docx|xls|xlsx|ppt|pptx>`, `GET /healthz`, `GET /metrics`; any other method gets `http.server`'s 501 page.

## 2. Rust implementation overview

`rust-services/doc-converter` — one binary (`doc-converter`, 1.4 MB, links only libc/libm/libgcc), hyper 1.x + tokio, 9 direct dependencies. The container image is Debian trixie + the same three LibreOffice `*-nogui` packages and font set as before. `doc-converter healthcheck` replaces the Python `urllib` healthcheck (the image has no Python).

## 3. Preserved architecture and service boundaries

Same independent microservice, same name, port (9000), network (`converter`), sandbox flags, env-var names and defaults, closed error-code set, headers, log line format and Prometheus metric names/format. Nothing was merged with another service. `services/doc-converter/` was not modified.

## 4. File / module mapping

| Python (`app/`) | Rust (`doc-converter/src/`) | Notes |
|---|---|---|
| `server.py` | `server.rs`, `main.rs` | hand dispatch (method, then path) like `http.server`; 60 s read timeouts; job runs in its own task so cleanup survives client disconnects; graceful drain (≤ 8 s) on SIGTERM |
| `convert.py` | `convert.rs` | `prlimit … -- soffice …` argv identical; env scrubbed to `PATH/HOME/LANG`; own process group killed on timeout **and** afterwards |
| `config.py` | `config.rs` | every `CONVERT_*`/`PORT` variable, same defaults; invalid values fail at startup naming the variable |
| `spec.py` | `spec.rs` | six kinds, magic bytes, pinned import filters, `CSV_FILTER` |
| `validate.py` | `validate.rs` | magic check; zip-bomb pre-check from the central directory (entries, total size, ratio, encrypted flag) |
| `sheets.py` | `sheets.rs` + `pycsv.rs` | `pycsv.rs` ports CPython's `csv` reader state machine and QUOTE_MINIMAL writer; output is byte-identical to `json.dumps(ensure_ascii=False)` |
| `errors.py` | `errors.rs` | |
| `metrics.py` | `metrics.rs` | hand-rolled text format; `repr(float)` reimplemented in `pyquirks.rs` |
| — | `pyquirks.rs` | `int()`, `repr(float)`, `urlparse().path`, `parse_qs`, `json.dumps` string escaping — each tested against vectors computed by the real interpreter |

## 5. Routes and endpoint coverage

3 handled routes + the 501 fall-through; all covered. 62 parity scenarios (`tests/parity/scenarios/`) cover: routing (trailing slash, query, `;params`, HEAD/PUT/DELETE), kind selection (missing/blank/unknown/uppercase/percent-encoded/repeated), request framing (missing/zero/negative/garbage/`+12` length, chunked without length, oversized declared length with no body), magic-byte confusion for all six kinds, the six happy paths, truncated/garbage/zip-bomb(ratio, entry count)/encrypted-entry inputs, macro-bearing ODT as DOCX, linked/`INCLUDETEXT` DOCX, formula XLSX, the output cap, the timeout, `busy` (503) under a one-slot instance, and `/metrics`.

## 6. Database and migration compatibility

None — the service has no database. Not applicable.

## 7. Kafka compatibility · 8. Redis compatibility

None — no Kafka or Redis. Not applicable.

## 9. Authentication and authorization

None, by design: the service is reachable only on the internal `converter` network and receives no secrets. The Rust image preserves this (no `env_file`, no CA mount, uid 10001, read-only rootfs, all capabilities dropped). `tests/security_check.sh` — a port of the legacy container checks with an added positive control — passes **18/18** (`evidence/…/security-check.txt`).

## 10. Shared crate dependencies

**None, deliberately.** The `bliss-*` crates in the design target services with a database, Kafka, JWT or an outbox; this service has none of those, and its log line and metrics text are exact hand-rolled contracts. The Python original's own stated principle is a minimal sandbox surface, so the dependency list is the whole non-stdlib surface: `hyper`, `hyper-util`, `http-body-util`, `bytes`, `tokio`, `nix`, `zip`, `form_urlencoded`, `uuid`.

## 11. Tests ported

| Suite | Result |
|---|---|
| Rust unit tests (`cargo test -p doc-converter --lib`) | **45 pass** (109 across the workspace incl. tools) — includes differential tests against **1,100+ vectors computed by CPython 3.13.14 in the legacy image**: 322 `repr(float)`, 443+8 CSV pack cases, 7 whole artifacts, `int()`/`urlparse`/`parse_qs`/`json.dumps` |
| Rust HTTP integration (`tests/http_integration.rs`) | **10 pass** — real server + real job pipeline + stand-in for LibreOffice: contract, busy, output cap, timeout (+ group kill), aborted upload, shutdown drain, workspace wiped before reply |
| **Original Python suite, unmodified** (`services/doc-converter/tests/test_server.py`, run against the Rust containers) | **15/15 pass**, on both the legacy-LibreOffice image and the production-style image |
| Container sandbox checks (`tests/security_check.sh`) | **18/18 pass** |

Test hygiene: a 90-run concurrent stress loop found three intermittent test-only defects (a Linux `ETXTBSY` race when a test `exec`s a script it just wrote while other test threads `fork`, at three sites; and a stand-in that wrote two sheets inside one timestamp tick). All fixed; the failing loop is now 0 failures in 90 full-package runs under 3-way concurrency. Production code was not involved.

Not ported 1:1 (see §16): `tests/test_inimage.py` (canary tests with positive controls), `tests/e2e/`, `tests/measure.py`.

## 12. Golden-file parity results

Harness: `golden-capture` (raw wire-level capture) → `response-diff` (rules with mandatory reasons) → `parity-runner`. Goldens captured from the **real Python service** (`task-board/doc-converter:63ecf26b`, the image running in production) are committed in `tests/parity/golden/python/`.

| Run | Result |
|---|---|
| **Control**: Python vs a second identical Python instance | 62/62 — the harness's noise floor; it is what exposed exactly which fields are dynamic |
| **Live**: Rust (on the *exact* legacy LibreOffice 25.2.3-2+deb13u8) vs Python | **62/62** — 59 identical + 3 with pinned accepted differences |
| **Golden**: production-style Rust image (LibreOffice 25.2.3-2+deb13u9) vs committed Python goldens | **62/62** — 59 identical + 3 pinned |

The only relaxations, each justified in `tests/parity/rules/*.json` and printed in every report: the `Server`/`Date`/`Connection` headers; `X-Preview-Duration-Ms` (must exist and be an integer); three PDF trailer fields LibreOffice stamps with the export time (`/CreationDate`, `/ID`, `/DocChecksum` — file lengths and every other byte are equal); metrics timing values and uptime; and the pinned status differences in §15. Everything else — status, all other headers, every body byte — is exact. The first parity run (before fixes) reported 45 failures, so the harness demonstrably detects divergence.

## 13. Performance comparison

`tests/parity/bench.sh`, same container limits (2 CPU / 1280 MB), one implementation at a time, **release-build** load generator, 2 runs (`evidence/…/bench-run{1,2}.json`):

| | Python | Rust |
|---|---|---|
| `GET /healthz`, 32 connections | 1.56–1.64 k rps, p50 3.8–3.9 ms, p99 ~209 ms | 18.3–18.7 k rps, p50 1.0 ms, p99 ~34 ms |
| Overload (32 conns vs 2 slots, mostly `503 busy`) | 1.12–1.14 k rps, **15–22 connection errors** | 12.2–12.4 k rps, 0 errors |
| docx / xlsx conversion, 2 conns (LibreOffice-bound) | p50 2.03 s / 1.88–1.94 s | p50 1.88–1.97 s / 1.80–1.91 s |
| Memory, idle | 19–20 MiB | 1–2 MiB |
| Memory, peak under conversion load (cgroup) | 348–357 MiB | 304–319 MiB |

Conversion latency is statistically the same: LibreOffice dominates. The Rust service wins only where the Python HTTP layer was the cost. **Not measured:** the legacy README's large-file table (200-page DOCX, 50 MB XLSX, 96 MB XLS). Fixtures were generated with the legacy generator and a `--large` corpus is wired up (`gen_parity_assets.py --large`, `run-parity.sh --scenarios-dir scenarios-large`), but the run was deliberately **not** done on the build host, which is the production machine and reported only 1.4 GB available memory at that point. The 65 k × 250 workbook (the worst case, 394 MB in the legacy table) was not generated at all (needs > 4 GB just to build). `docker stats` memory includes the tmpfs; the "after" figures were noisy and are not claimed.

## 14. Docker and CI status

- `rust-services/doc-converter/Dockerfile`: multi-stage, pinned base digests, `cargo build --release --locked`, uid 10001, `HEALTHCHECK`. Production-style image 762 MB (legacy 816 MB). `RUNTIME_BASE` build-arg exists only to run the parity experiment on the legacy LibreOffice.
- Toolchain: `rust-services/docker/toolchain.Dockerfile` (rustc 1.100.0, clippy, rustfmt, cargo-deny 0.21.0, cargo-audit 0.23.0); nothing is installed on the host.
- Gates run locally: `cargo fmt --check` clean; `clippy --workspace --all-targets -D warnings` clean; `cargo test --workspace` 109 pass; `cargo deny check` advisories/bans/licenses/sources ok; `cargo audit` clean (106 crates). **The gates caught a real issue:** the first dependency set used `zip` 4.6.1, which carries four RustSec advisories (one rated 9.1) in `extract()`; the service never calls `extract()`, but it was upgraded to 9.6.1 regardless.
- `.github/workflows/rust-services.yml` is written (actions pinned by the SHAs `ci.yml` already uses) but **has not run on GitHub**.

## 15. Known differences from the Python service

1. **Malformed `Content-Length`** (`abc`, `-5`, `+12`, …): hyper rejects framing errors in the protocol layer with **400** before routing; Python answered 415 (or, for `+12`, accepted it as 12 and ran a job → 422). Pinned in the rules for `032`, `035`, `991`. No well-formed caller (httpx, Go `net/http`) can trigger this. Corollary: `+12` no longer counts as a `docx/unconvertible` in metrics.
2. Error responses carry an explicit `Connection: close` (Python closed the socket silently); `Server` banner differs; reason phrases are not compared.
3. A client that resets mid-upload is accounted `unconvertible` (Python: `internal` for a reset, `unconvertible` for an early EOF). Unobservable — the client is gone.
4. `int()` accepts non-ASCII decimal digits in CPython; this port accepts ASCII only (can't arrive over HTTP; env values are ASCII).
5. Zip pre-check uses the `zip` crate instead of CPython's `zipfile`; both read the central directory only, but their tolerance for malformed archives may differ at the edges. LibreOffice remains the final authority.
6. Shutdown drains in-flight conversions (≤ 8 s) instead of dying immediately; workspace dirs are 0700 throughout (Python's intermediate dir was 0755).
7. HTTP stack is hyper directly, not axum (ADR default): the service has one hand-dispatched handler and needs exact control of framing/timeouts. Recorded for the ADR owner.
8. Two new, additive log events on a failed `soffice` spawn/wait (`spawn_failed`, `wait_failed`, with the OS error text, which is never document-controlled). The Python service swallowed these into an unexplained `internal`.
9. Compose healthcheck must change (the Python one calls `python`); provided as an overlay (`deploy/docker-compose.rust.yml`, merge semantics verified on an extracted base).

## 16. Unresolved issues and risks

- **Large-file performance** not re-measured (§13).
- **In-image canary tests with positive controls** (`test_inimage.py`: macro/link/formula must not fire, and fire under a permissive profile) are not ported. Mitigations in place: the profile template is the *same file* (single copy, copied into the image), the copy is pinned byte-identical by a unit test, and parity scenarios 066–068 show identical outputs for macro/link/formula documents. A direct canary test remains to be written.
- Zip-parser differential fuzzing not done; `tests/e2e/` (Node/jwks harness) not run.
- **Sheet order is a heuristic, inherited unchanged.** Workbook order is recovered from the order LibreOffice *wrote* the per-sheet CSVs (mtime, then inode number — which only increases on tmpfs). That is what the Python service does, it is what production runs on (`/tmp` is a tmpfs), and real-LibreOffice parity matched it; but two sheets written inside one filesystem timestamp tick on a non-tmpfs filesystem could come out in the wrong order. Not changed here because inventing a different rule would silently change behaviour; flagged for the service owner.
- CI workflow unexecuted. No shadow validation, deployment or production verification.
- **Host observation (not caused by this work):** the build host reported 28 GB RAM at session start and 7.4 GB later (uptime 1 h 28 m). Heavy jobs should run on a CI runner, not this production machine.

## 17. Rollback instructions

Cutover is a one-service image swap with no state to migrate (no DB/Kafka/Redis/jobs). Both implementations claim the single `doc-converter` service name, so only one runs at a time.

```bash
# forward (overlay changes only the doc-converter service)
docker compose -f docker-compose.prod.yml -f rust-services/doc-converter/deploy/docker-compose.rust.yml up -d --build doc-converter
# rollback = the same without the overlay; the Python image is never removed
docker compose -f docker-compose.prod.yml up -d doc-converter
```

Retain `task-board/doc-converter:<tag>` until the rollback window ends; legacy deletion is a final activity and has not been proposed.

## 18. Final migration gate status

| Gate | Result | Evidence |
|---|---|---|
| Source analysis | **PASS** | §1, §5 |
| Architecture | **PASS** | §3 |
| Build (independent) | **PASS** | `cargo build -p doc-converter`; Docker image |
| Unit tests | **PASS** | 45 |
| Integration | **PASS** | 10 hermetic + real-LibreOffice parity |
| HTTP contracts | **PASS** (3 pinned differences) | 62 scenarios, 15 original tests |
| Event / Redis / Database | **N/A** | no Kafka, Redis, DB |
| Security | **PARTIAL** | sandbox 18/18, deny/audit clean, hostile corpus pass; canary tests with positive controls, zip fuzzing not done |
| Observability | **PASS** for log and metrics formats (differential); dashboards/Prometheus not checked (observability stack is not running on the host — audit BW-06) | |
| Performance | **PARTIAL** | small-fixture benchmark ×2; large-file table not repeated |
| Deployment | **PASS** (image + overlay) — never deployed | |
| Rollback | **PASS** (documented; Python image untouched) — not exercised | |
| Documentation | **PASS** | this report |

**Gate: OPEN** (Security and Performance partial). Completion state reached: *implemented → unit tested → integration tested → parity validated*. Not reached: shadow validated, deployed, production verified.
