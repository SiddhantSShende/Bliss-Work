# Owner recovery runbook

**Audience:** the two people who may perform it — a support/operations engineer (the *requester*) and a security or operations lead (the *approver*).
**Last verified:** 2026-11-05, against migrations 0026–0031 on a scratch Postgres (nothing here was run against production).
**Scope:** an organization whose Owner cannot act and has no way to transfer ownership themselves. This is the only supported way to change an Owner without the Owner's own consent.

> This procedure hands an organization to someone. It is not a way to make an admin more powerful, to help a customer who is merely locked out of their *own* account, or to resolve a dispute between admins. If the Owner can still sign in (or can be put back in by an ordinary account recovery), use that and stop.

The in-product alternative, a super-admin recovery request with a 72-hour cooling-off period, is **planned and not built** (see [Planned capability](#planned-capability-super-admin-recovery-with-a-72-hour-cooling-off)).

## 1. When this applies

Recovery is allowed only when **all** of these hold:

1. The organization is live (not deleted, not past its grace period).
2. One of:
   - **No valid Owner on record.** It appears in `org_owner_review` with `problem = 'no_owner'` or `'invalid_owner'` (every org the 0026 migration could not assign a founder to; an Owner who is no longer an active admin).
   - **A valid Owner who is permanently unreachable** (left the company, died, lost every credential), **and** ordinary account recovery was tried and failed: password reset to their registered address, then their MFA backup codes. Record both attempts in the ticket.
3. A **legal authority** for the organization asks for it, out of band: a contract signatory or the billing/legal contact on the customer account — **not** an admin of the organization. Admins asking for more power is exactly what this procedure must not serve.
4. The proposed successor is an **existing, active admin of that organization who has verified MFA** (TOTP enrolled and confirmed). The database refuses anyone else, so there is nothing to negotiate: if the right person has no MFA, they enrol first.

Not eligible: an org with a deletion pending (cancel it first, as the Owner — if there is no reachable Owner, escalate); a request that arrives only through the product's chat/email/support form; a successor who is not already an admin; creating a new account to be the Owner.

## 2. Evidence to collect (attach to the ticket before anything runs)

| Evidence | Why |
|---|---|
| The requester's identity and authority, verified through a channel you did not receive the request on (call-back to a number already on the customer record) | Proves the request is the organization's |
| Written statement naming the successor and why the Owner cannot act | The reason that goes in the audit record |
| Proof the Owner's own recovery was attempted (reset email sent, backup codes unavailable) — or why it cannot be (departed employee) | Shows recovery was a last resort |
| The successor's confirmation, from the verified channel, that they accept | Prevents assigning someone who does not know |
| Output of `SELECT * FROM org_owner_review WHERE org_id = '<org>'` | The system's own view of the problem and the candidate admins |

## 3. Two-person approval

The **requester** gathers the evidence and prepares the statement. The **approver** — a different person, not in the requester's reporting line for this ticket — reads the evidence and approves in the ticket. Only then does anyone run SQL.

`assign_org_owner()` takes both names and **refuses to run if they are the same** (case- and space-insensitive). It cannot prove they are different humans; it makes "one person did this alone" unrecordable. Use real, individually attributable identities (`name@company`), never a shared account.

## 4. Execute

Use a superuser (or the migration role) session on `authdb`. Everything below is one transaction: if any step is refused, **nothing** is changed or recorded.

```sql
BEGIN;
SELECT set_config('app.bypass_rls', 'on', true);          -- the tables are row-level secured

-- 1. Re-check the state and the candidates.
SELECT * FROM org_owner_review WHERE org_id = '<org uuid>';
SELECT id, username, status, user_has_verified_mfa(id) AS mfa
  FROM users WHERE id = '<successor uuid>' AND org_id = '<org uuid>';

-- 2. The assignment. Requester and approver are two different people.
SELECT assign_org_owner(
  '<org uuid>', '<successor uuid>',
  'requester@yourcompany', 'approver@yourcompany',
  'TICKET-1234: <one sentence: who asked, how verified, why the Owner cannot act>');

-- 3. Verify BEFORE committing.
SELECT owner_user_id FROM orgs WHERE id = '<org uuid>';                       -- = successor
SELECT * FROM org_owner_assignments WHERE org_id = '<org uuid>' ORDER BY assigned_at DESC LIMIT 1;
COMMIT;      -- or ROLLBACK; to abandon
```

What the function does, and what refuses it:

| Refused | Because |
|---|---|
| Requester = approver | Two-person rule |
| Successor is not an *active admin of this org* | `orgs_owner_guard` trigger (migration 0027) |
| Successor has no verified MFA (flag without a factor, or disabled) | `orgs_owner_guard` trigger (migration 0028) |
| Successor is already the Owner | No duplicate records |
| Organization unknown or already purged | — |

On success, in the same transaction it: moves `orgs.owner_user_id`; **revokes the former Owner's refresh tokens** (their credentials may be the reason for the recovery); writes an append-only row to `org_owner_assignments` (who asked, who approved, why, when); and enqueues an `org.ownership_recovered` event. The authorization-version trigger (migration 0029) bumps both people, so **every outstanding access token of the former and the new Owner stops working everywhere within seconds** (see [OWNER_GOVERNANCE.md](OWNER_GOVERNANCE.md)).

It does **not** change anyone's role. The former Owner, if they still exist, keeps whatever role they had; decide separately, and by the normal in-product rules (now only the new Owner may demote an admin).

## 5. After the commit

1. Confirm in the product: the new Owner signs in, sees the **Owner** badge on their own member page and can open *Transfer ownership*.
2. Confirm the former Owner's sessions are gone: `SELECT count(*) FROM refresh_tokens WHERE user_id = '<former>' AND NOT revoked;` → 0.
3. Confirm the audit evidence: the `org_owner_assignments` row, and the `org.ownership_recovered` outbox event published.
4. Tell the customer's legal authority, through the verified channel, who is now the Owner. Tell the new Owner they can (and should) review the admin list: in this org, **only the Owner can change, suspend or remove an administrator**.
5. If the audit archive is configured, run `python -m app.jobs.audit_reconcile --org <uuid>` and attach the output.
6. Close the ticket with the evidence list.

## 6. If it goes wrong

| Symptom | Meaning | Do |
|---|---|---|
| `check_violation: ... must be an active org_admin` | The successor is not an active admin here | Do **not** promote them as part of this ticket. Escalate; an admin must be created by the normal invite flow first. |
| `check_violation: ... verified multi-factor authentication` | Successor has no MFA | They enrol (Settings → Security); re-run. |
| `... two different people` | Requester = approver | Get the second person. |
| Statement hangs | Another transaction holds the org row (an Owner transfer in flight) | Wait; if it is still blocked after a minute, find the blocker in `pg_stat_activity` and let it finish. The assignment then re-reads state. |
| Committed to the wrong person | The record is append-only and the trigger will not let anyone else be assigned without the same two-person step | Run the procedure again with a new ticket naming the correct successor; both assignments remain in the record. |
| Anything suggesting the request itself was fraudulent | — | `ROLLBACK` if still open; otherwise recover the previous Owner by the same procedure, revoke sessions of the wrongly-assigned person, and open a security incident. |

## 7. Escalation

- The legal authority cannot be verified, or two approvers disagree → **stop**; the organization stays as it is.
- The successor and the legal authority are the same person and that person is an admin: acceptable, but the approver must note that explicitly in the ticket.
- Suspected account takeover of the current Owner → security incident, not this runbook. Revoke their sessions first (`UPDATE refresh_tokens SET revoked = true ...` is not enough alone: the authorization version must also move — use the in-product *End session* or `SELECT authz_bump(ARRAY['<user>']::uuid[])`).

## Planned capability: super-admin recovery with a 72-hour cooling-off

**Not implemented.** Documented so it is built to this shape rather than as an emergency endpoint:

1. A super-admin files a *recovery request* naming the org, the successor and the evidence; it is recorded, and a **second** super-admin must approve (two-person, enforced by the API, not by convention).
2. On approval a **72-hour cooling-off** starts. During it, the current Owner (if any) and **every admin** of the organization are notified by in-app notification and email, with the requester, the successor and a one-click *Cancel* available to the Owner and to any admin.
3. Any cancellation by the Owner ends the request permanently (a reachable Owner is, by definition, not dead). A cancellation by an admin pauses it for review by a third person.
4. After 72 h without cancellation, the completion runs the same function, with the same database refusals, and the same session revocation and audit record.
5. Rate-limited per org (one request open at a time, a 30-day lockout after a cancelled request), and every step is an `audit_log` entry visible to the organization's admins.

It needs: the request table and states, the notification fan-out (the `org.delete_*` consumers show the pattern), the super-admin UI, and a decision on who may be the second super-admin. Until then this runbook is the only path.
