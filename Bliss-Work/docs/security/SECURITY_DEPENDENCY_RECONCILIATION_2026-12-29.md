# Security Dependency Reconciliation — 2026-12-29

> **r1 record (kept because the ledger evidence column cites this path).** Superseded for current status by the r2 pass: 7 vulnerable package versions remain (pytest fixed), see [SECURITY_RISK_REGISTER.md](SECURITY_RISK_REGISTER.md#5-dependency-status) and [SECURITY_REMEDIATION_PROGRAMME.md](SECURITY_REMEDIATION_PROGRAMME.md) section 4.1 (which also lists the corrections to this file: billing-svc has no OTel pins; libsqlite3-sys/rsa are FALSE_POSITIVE_VERIFIED, not NOT_REPRODUCIBLE).

## Method
Independent OSV-Scanner run over all 39 manifests, before and after. Before: **16** vulnerable package versions. After: **8** remain.

## Changes applied (working tree only)
- **Python:** python-multipart 0.0.20→0.0.37; pillow 12.3.0→13.0.0; pyjwt[crypto] 2.13.0→2.15.0 (the reviewer noted 2.15.1 exists; 2.15.0 was kept); OpenTelemetry sdk/exporter 1.44.0→1.46.0 and instrumentation 0.65b0→0.67b0 (auth, email-worker, integrations, sticky, task, telemetry, shared/tracing; billing-svc has no OTel pins). Resolver note: sdk 1.45.2+0.66b0 and sdk 1.46.2 conflicted; 1.46.0+0.67b0 resolves.
- **Go:** klauspost/compress v1.20.2; go-smtp v0.25.1; chi v5.5.0; OTel v1.47.0; grpc v1.83.2 (an earlier draft said 1.83.1 — wrong); otelhttp 0.70.0, x/crypto, x/sync, protobuf, httpsnoop also moved up as transitive effects of `go get`; x/sys v0.50.0; x/net v0.64.0; x/text v0.44.0; base image digest → Go 1.26.12 (`sha256:4d2cf55d…`).
- **npm overrides:** vite 6.4.6, parse5 8.1.1, semver 5.7.3/6.3.2/7.8.6 (by range and nested), node-forge ^1.5.0 (1.6.0). Lockfile delta checked to contain only intended changes.
- **Rust:** lettre 0.11.26 (+email-encoding 0.4.4), serde_json 1.0.157. **Two further edge re-resolutions occurred and were initially unreported:** `os_pipe` now depends on `windows-sys 0.48.0` (was 0.61.2; Windows-only) and `tempfile` on `getrandom 0.3.4` (was 0.4.3). Both are older versions already present in the lock; `cargo metadata --locked` passes and the Rust test run (1414 pass) used this lock. Unexplained by cargo; harmless but not reviewed for advisories beyond the OSV scan, which is clean for them.
No checksums or versions were invented; every version was resolved by the package manager or registry.

## Independent review
A separate reviewer re-ran OSV over all 39 manifests: the same 8 vulnerable package-versions, none missing or extra. Every Go version exists on the proxy and `go mod verify` / `go mod tidy -diff` are clean; every npm override and Python pin exists on its registry; lockfile moves are all upward.

## Remaining 8 (all recorded, none suppressed)
| Package | Why remains | Status |
|---|---|---|
| pillow 13.0.0 | GHSA with no fixed release; `ImageMath` unused | BLOCKED_EXTERNAL |
| pytest 8.3.4 | dev-only; fix needs pytest-asyncio 1.x migration | OPEN |
| chrono 0.4.45 | "unmaintained" advisory, no fix | BLOCKED_EXTERNAL |
| ttf-parser 0.25.1 | "unmaintained", only via `ab_glyph` bundled CAPTCHA font | BLOCKED_EXTERNAL |
| libsqlite3-sys, rsa | in lockfile but **not in the compiled graph** (`cargo tree -i`) | FALSE_POSITIVE_VERIFIED (lockfile-only; not compiled) |
| css-what 6.2.2, domutils 3.2.2 | react-native-svg → css-select ^5 pin; needs css-select 7; only local QR SVG rendered | BLOCKED_EXTERNAL |

AxeBOM SCA and OSV-only per-advisory dispositions: per-component tables (corrected, r2 statuses) in [SECURITY_RISK_REGISTER.md section 5](SECURITY_RISK_REGISTER.md#5-dependency-status); the former master ledger report was merged into [SECURITY_REMEDIATION_PROGRAMME.md](SECURITY_REMEDIATION_PROGRAMME.md) on 2026-12-30.
