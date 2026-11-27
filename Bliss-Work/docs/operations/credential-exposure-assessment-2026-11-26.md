# Credential exposure assessment — 2026-11-26

**No secret value appears in this document.** Findings are by name, count and yes/no comparison only.

## Scope
Copies of `.env` / `.env.prod` seen in another Claude session's scratchpad (`/tmp/claude-1000/.../43b1711d…/scratchpad/js/`),
and whether any secret reached a place that persists or is transmitted.

## Findings
| Question | Answer | Evidence |
|---|---|---|
| Do copies still exist? | **No.** The scratch copy lived on the RAM-backed `/tmp` tmpfs and was destroyed by the 06:16 reboot. A SHA-256 search of `/home /tmp /var/tmp /root /opt /srv /etc` found only the two real files plus one older **0600** backup in `~/rnr-backups/` | `find` + `sha256sum` match |
| Ownership / access | the scratch copy: owner `blisswork`, in directories mode **0700**, so only that user (and root) could reach it. Only one interactive account exists on this host (`blisswork`) | `stat`, `/etc/passwd` |
| **Real files' permissions** | **`.env` and `.env.prod` are mode 0664: world-readable.** Any local account or process, not just the owner, can read them. Today that is theoretical (one human account) but it is wrong for secret files | `stat` |
| In git? | No. Both gitignored; never added in any commit; `keys/*.pem` also gitignored and untracked | `git check-ignore`, `git log --diff-filter=A` |
| Stored elsewhere on disk | transcripts under `~/.claude` (203 MB, 34 sessions): dir `0700`, files `0600` | `stat` |
| Transmitted | **Possibly yes, in one case.** Tool output in an agent session becomes model context, so any secret printed by a command was sent to the model provider *and* stored in the local transcript | see below |
| Logs | no container log line and no journald line this boot contains a secret-shaped assignment; shell history has none | counted |

### What reached transcripts (names only)
A scan of all 34 session transcripts for `NAME=value` with secret-style names found **7 assignments in 3 transcripts**:

| Transcript (session id prefix, last write) | Name | Is the value the **current** one in `.env`/`.env.prod`? |
|---|---|---|
| 02a269f7… (2026-11-25 10:50Z, the RNR migration session) | `TELEMETRY_DB_PASSWORD` (x2) | **YES** |
| 588c3ab9… (2026-11-13) | `BILLING_DB_PASSWORD` (x2) | no (stale or test value) |
| 7d5279d4… (2026-11-24) | `INTEGRATIONS_INTERNAL_TOKEN` (x3) | no (stale or test value) |

**Not found in any transcript:** `DATA_MASTER_PASSPHRASE`/`SALT`, JWT/signing keys, Razorpay, LiveKit, TURN, Redis, the Postgres
superuser password, SMTP, Grafana. Limits of the scan: it matches `NAME=value` text; it would miss secrets in JSON, base64 or other forms, and it did not read docker/journal history beyond counting lines.

## Assessment
- **Exposure level: low-to-moderate and narrow.** One live credential (the `telemetry_user` database password) has left the host via
  agent context and sits in a local transcript. Its blast radius is the `telemetrydb` database (which holds telemetry, not credentials
  or message content) and is further limited if Postgres' published port is only reachable from an allowlist (as the compose file
  states). The crown-jewel secrets were not exposed.
- **The world-readable file mode is the more important standing issue** than the transcript hit.

## Recommended actions (none performed; they change production secrets or files)
1. **Rotate `TELEMETRY_DB_PASSWORD`** (authorize first): `ALTER ROLE telemetry_user PASSWORD '<new>'` in Postgres, update `.env.prod`, recreate the two `telemetry-svc` containers so they pick it up, verify `/readyz`. Brief telemetry-svc reconnect only.
2. `chmod 600 .env .env.prod` (and keep `keys/ed25519_private.pem` at 0600). Compose reads these as the invoking user, so nothing breaks; re-run the compose config check afterwards.
3. **Treat transcripts as sensitive**: `~/.claude` is already 0700; keep it that way, and prune old transcripts you do not need.
4. **Session hygiene**: no session should copy `.env`/`.env.prod` into scratch. For tests use generated dummy values (`scripts/check-resource-policy.py` shows how: a throwaway env file of `ci-dummy-value`). Commands must not `cat`/`env`/`printenv` secret files into the terminal.
5. Rotate `INTEGRATIONS_INTERNAL_TOKEN` and the billing DB password only if those transcript values are believed to still be in use anywhere (they differ from current values, so likely not).
