# Desktop OTA — operations runbook

Audience: the on-call platform operator. All changes are made in the **Admin Panel → Product → Desktop controls** (or the
`/admin/v1/feature-control` API). Requires the super-admin credential and `features:manage` (or `features:view` to look).

**Nothing in this document has been exercised against production.** Procedures were derived from the code and the sandbox tests.

## 0. Mental model

* Two scopes: **Global** (everyone) and **Organisation override** (one workspace, applied on top).
* Precedence: default → global → organisation → kill switches → parent module off.
* Clients pick up a change within their TTL (default 15 min) or immediately on focus/online/"Check again". There is no push.
* A client that cannot reach the server keeps its last valid config until `maxStaleSeconds` (default 7 days), then reverts to
  defaults (everything on).
* Hiding a module does **not** block its API. For a security incident use the backend controls (suspend the org, revoke
  access, etc.) in addition.

## 1. Emergency: switch a feature off for everyone

1. Desktop controls → Scope **Global** → tick **Kill switch** on the feature → reason ("INC-123 mail send loop").
2. **Preview changes** → read the high-impact box → tick the confirmation → **Publish**.
3. Verify: the history shows `v<N> kill_switch`; for a sample org open *Scope: Organisation → Effective* and confirm
   "GLOBAL KILL SWITCH".
4. Expect ≤ 15 min (default TTL) for open clients. Tell support that "Check again"/restart is instant.

**Undo:** untick the kill switch and publish, or History → **Roll back** to the revision before it.

## 2. One organisation only

Scope **Organisation override** → choose the org → set feature to *off* or tick its kill switch → Preview → Publish.
To remove an override entirely, set each feature back to **inherit**.

## 3. Retire an old desktop build

1. Publish the new build to the Store first. Wait until it is actually installable.
2. Set `recommendedVersion` and `notify` (soft nudge) — publish. Watch support volume.
3. Only then set `minimumSupportedVersion` + `restrict` (needs confirmation). Provide the Store URL and a short message.
4. **Rollback is the escape hatch** if the new build has a problem: clients stay gated until they refresh, so act fast.

Never set `restrict` with a minimum above the newest version actually published.

## 4. Roll back a bad change

History → find the last good revision → **Roll back to vN** → reason → (confirm if high-impact). A rollback is a new
revision (history is never rewritten). Revisions that no longer validate under today's schema are greyed out.

## 5. Reading the system

* *Effective for this organisation* table: current value of every feature and why.
* History: who, when, why, the exact diff, and (in `admin_audit_log`, action `feature_control.*`) the hash-chained entry.
* Server logs: `feature_control_published`, `feature_control_kill_switch`, `feature_control_rejected`, `client_config_read_failed`.
* Client logs (renderer, warn): `featureControl:*` events — names and counts only, never payloads or identities.

## 6. Symptoms

| Symptom | Likely cause | Action |
|---|---|---|
| Users report a module missing | kill switch / org override / parent module off | Effective table for that org |
| Users stuck on "Update required" | `restrict` + minimum above their build | Roll back or lower the minimum; tell them "Check again" |
| Change not visible | TTL not elapsed, or client offline | Wait ≤ TTL; "Check again"; check connectivity |
| Publish fails `stale_base_version` | someone else published | Reload, review, re-apply |
| Publish fails `invalid_configuration` | see the listed paths | fix the field; values are not echoed |
| `/config/client` returns 503 | DB problem | clients keep their last config; fix the DB |
| Admin Panel signs you out on Publish | missing `features:manage` (F4) | have a role with the permission assigned |

## 7. Deployment notes (not performed)

* Migration `0044` is additive and idempotent; rollback script is in `services/auth-svc/rollback/` (drops history).
* Before applying: resolve migration `0043` / donation-row blockers (SECURITY F7) and verify the prod DB role (F8).
* Deploy auth-svc first, then publish nothing until the desktop build containing this client is released.
