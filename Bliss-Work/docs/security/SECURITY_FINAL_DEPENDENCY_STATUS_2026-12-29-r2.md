# Security Final Dependency Status — 2026-12-29 (r2)

Final independent OSV-Scanner 2.8.1 run over a snapshot of the working tree (all manifests incl. lockfiles): **7 vulnerable package versions remain** (16 at the start of the programme; 8 after round 1; `pytest` fixed in this round). Raw output: `scan-output-2026-12-29/osv.json`; trivy 0.77.0 fs scan agrees (11 vulnerability rows = css-what ×3, domutils ×6, rsa, pillow).

| Package | Advisory | Why still present | Reachable? | Status |
|---|---|---|---|---|
| css-what 6.2.2 | 3 GHSA (parser stack overflow / delimiter re-emission) | react-native-svg (even latest 15.16.2) depends on css-select ^5; the fix needs css-select 7 which is ESM-only and **breaks the mobile Jest import** (tested) | no code imports `react-native-svg/css`/css-select; not bundled | BLOCKED_EXTERNAL |
| domutils 3.2.2 | 6 GHSA (deep-nesting DoS) | same chain | same | BLOCKED_EXTERNAL |
| pillow 13.0.0 | GHSA-rr9w (ImageMath) | no fixed release exists (13.0.0 is latest) | `ImageMath` unused | BLOCKED_EXTERNAL |
| chrono 0.4.45 | RUSTSEC-2026-0543 unmaintained | 0.4.46 is also flagged | informational | BLOCKED_EXTERNAL |
| ttf-parser 0.25.1 | RUSTSEC-2026-0192 unmaintained | no newer release | only via ab_glyph → auth-svc CAPTCHA with a compiled-in font | BLOCKED_EXTERNAL |
| rsa 0.9.10 | RUSTSEC-2023-0071 (Marvin) | lockfile-only sqlx driver entry | not compiled (`cargo tree -i` nothing) | FALSE_POSITIVE_VERIFIED |
| libsqlite3-sys 0.30.1 | RUSTSEC-2026-0459 | lockfile-only | not compiled | FALSE_POSITIVE_VERIFIED |

Changes this round: pytest 8.3.4→9.0.3 and pytest-asyncio 0.25.x→1.5.0 in 19 `requirements-dev.txt` (+ regenerated `task-svc/wheelhouse.lock.txt`, hashes from the downloaded wheels); nine observability images pinned by registry digest (equal to the tested local images); the Go/Python/npm/Rust bumps of round 1 stand. `services/shared/authzver` still has `golang.org/x/sys v0.45.0` (not flagged by OSV 2.8.1). Not re-run: `cargo audit`/`cargo deny` (binaries not in the lean image; own RustSec-snapshot matcher + OSV used instead), Gradle/CocoaPods native dependencies (not analysed).
