# Dependency audit: cargo deny + cargo audit (2026-11-25)

Written for: the release owner and security reviewer. Evidence class: executed tools, real output (`deny.log`, `audit3.log` are quoted below).

## How it was run (isolated)

| Item | Value |
|---|---|
| Tools | `cargo-deny 0.22.1`, `cargo-audit 0.23.0`, installed with `cargo install --locked --root <scratch>/tools` using a **separate `CARGO_HOME`** and `CARGO_TARGET_DIR` under the session scratch directory |
| Not touched | `~/.cargo/bin` (14 entries before and after), global toolchains, the 36 GB `cargo-target`, any production service |
| Advisory DB | RustSec `advisory-db` HEAD `10db6998b5d74ec438bcf0763125bd425a068a8f`, committed **2026-11-24 22:47 +0100** (one day old), **1567 advisories** loaded, 411 lock entries scanned |
| `cargo audit` fetch | its own fetch failed twice (`Failed to consume the pack` / `Transport handshake failed`, a transport problem, not an audit result); it was run with `--db <deny-fetched clone> --no-fetch`, which is the same RustSec data `cargo deny` had just fetched |
| Policy | the repo's own `deny.toml` (all-features graph), `.cargo/audit.toml`, and the reachability conditions of `tools/dev/audit.sh` |
| Commands | `cargo deny --locked check --show-stats`; `cargo audit --db <db> --no-fetch`; `audit.sh` (reachability part, final `cargo audit` line replaced by the above) |

## Results

| Run | Before fixes | After fixes |
|---|---|---|
| `cargo deny check` | **FAILED**: advisories 1 error, licenses 1 error (exit 5) | **ok** (exit 0): advisories ok, bans ok (22 warnings), licenses ok, sources ok |
| `cargo audit` | **1 vulnerability** + 1 allowed warning (exit 1) | 0 vulnerabilities, 1 allowed warning (exit 0) |
| `audit.sh` reachability | chrono condition **stale** (expects `rskafka`, which no longer exists) | passes with the corrected expectation |

## Findings

| # | Identifier | Crate | Severity | Reachable? | Exploitable here? | Recommendation | Status |
|---|---|---|---|---|---|---|---|
| 1 | **RUSTSEC-2026-0592** (stack overflow in `Url::origin()` on deeply nested `blob:` URLs) | `url` 2.5.8 (via reqwest, redis, sqlx, lettre) | vulnerability (DoS: process abort) | **No.** Searched all 266 registry crates in the normal build graph: only `url` itself calls `.origin()` (`quirks.rs`, `lib.rs`); no first-party code and no other dependency does | **No**: nothing can feed an untrusted `blob:` URL to `origin()` | upgrade to >= 2.5.9 | **FIXED**: `cargo update -p url --precise 2.5.9`; lock delta = `url` 2.5.8 -> 2.5.9 and its own dependency `form_urlencoded` 1.2.2 -> 1.2.3, nothing else |
| 2 | licence policy: `0BSD` not allowed | `quoted_printable` 0.5.2 (via lettre 0.11 -> email-worker) | policy (not a vulnerability) | n/a (linked into email-worker) | n/a | 0BSD is permissive, OSI-approved, no attribution or copyleft duty: add to the allow-list | **FIXED**: `"0BSD"` added to `deny.toml` with a comment. A reviewable policy change, recorded here for the owner |
| 3 | **RUSTSEC-2026-0192** (`ttf-parser` unmaintained, informational) | `ttf-parser` 0.25.1 <- `owned_ttf_parser` <- `ab_glyph` 0.2.32 <- **auth-svc** (the new CAPTCHA renderer) | informational, **no vulnerability reported** | yes, linked into auth-svc | **No**: the only font parsed is the bundled, unmodified DejaVu Sans Bold file embedded with `include_bytes!`; no untrusted font data ever reaches the parser. Same dependency would come with `fontdue`/`rusttype` alternatives | accept; re-evaluate if a maintained pure-Rust font parser is approved, or if the renderer ever loads external fonts | **ACCEPTED RISK** (documented here; `cargo audit` reports it as an allowed warning, `cargo deny` does not fail on it). Introduced by this remediation |
| 4 | RUSTSEC-2026-0543 (`chrono` unmaintained, informational), ignored by policy | `chrono` 0.4.45, direct dep of **telemetry-svc** and **integrations-svc** | informational | yes | no: timestamp handling of validated values, not network parsing | keep the ignore; revisit with owner decision D-C1 | **STALE JUSTIFICATION FIXED**: policy text and `audit.sh` still said "only via rskafka", which left the workspace with the rdkafka switch (D-10). `deny.toml`, `audit.toml` and `audit.sh` now state and enforce the real dependents. Without this, `audit.sh` would have failed |
| 5 | RUSTSEC-2023-0071 (rsa Marvin), RUSTSEC-2026-0459 (libsqlite3-sys), ignored by policy | `rsa`, `libsqlite3-sys` | vulnerabilities in lock-only crates | **No**: `cargo tree -i` for `rsa`, `libsqlite3-sys`, `sqlx-mysql`, `sqlx-sqlite` all print "nothing to print" | no | keep the ignores | **VERIFIED still valid** (re-proved on the final lock) |
| 6 | duplicate versions (`bans.multiple-versions = "warn"`) | 22 crates: `base64`, `foldhash`, `hashbrown`, `nix`, `r-efi`, `rand`, `rand_chacha`, `rand_core`, `redox_syscall`, `syn`, `thiserror`, `thiserror-impl`, `getrandom` (3), `windows-sys` (3), `windows-targets`, `windows_*` (8 target triples) | hygiene | n/a | no | tolerated by policy (`warn`); most are Windows target crates never built on Linux, the rest are ecosystem splits (`rand` 0.8/0.9, `thiserror` 1/2) | **ACCEPTED** (policy-level warnings, unchanged) |
| 7 | `license-not-encountered`: `MPL-2.0` allowance unused | n/a | hygiene | n/a | n/a | leave (harmless, may be needed by future crates) | accepted |

No yanked crates (`yanked = "deny"` passed), no unknown registries or git sources (`sources ok`), no wildcard dependencies.

## Dependency changes made during this remediation (complete list)

| Change | Why |
|---|---|
| `+lettre 0.11.24`, `+async-trait 0.1.92`, `+email-encoding 0.4.3`, `+email_address 0.2.10`, `+nom 8.0.0`, `+quoted_printable 0.5.2` | Q-LETTRE (email-worker SMTP), explicit owner authorisation |
| `+ab_glyph 0.2.32`, `+ab_glyph_rasterizer 0.1.10`, `+owned_ttf_parser 0.25.1`, `+ttf-parser 0.25.1` | CAPTCHA renderer (Q-CAPTCHA; font rasterization). `flate2` and `crc32fast` (PNG writer) were already in the lock with identical feature sets |
| `url 2.5.8 -> 2.5.9`, `form_urlencoded 1.2.2 -> 1.2.3` | RUSTSEC-2026-0592 fix |
| nothing else | verified by `name+version` diff of `Cargo.lock` against the frozen lock `fde785e2...` |

## Residual / release notes

* The advisory DB is a point-in-time snapshot (2026-11-24). Re-run both tools in CI at release time; `.github/workflows/rust-services.yml` has never executed on GitHub.
* `cargo audit` could not fetch its own DB from this host; CI must fetch normally.
* Duplicate-version warnings and the two informational "unmaintained" crates (`chrono`, `ttf-parser`) are the only open items. There are **no open vulnerabilities**.
