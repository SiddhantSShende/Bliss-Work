# D-02 — Email and notification data isolation

**Status:** separate recommendations prepared; both owner decisions remain open
**Scope:** `email-worker` and `notification-svc`. No production schema or policy changed.

## Exact unresolved questions

1. **Email:** Are `email_consumed` and `mail_transport` global operational
   coordination records or must they be tenant-scoped? If tenant-scoped, is a schema
   change approved despite the lack of reliable organization attribution for
   historical rows? Which access and retention rules apply?
2. **Notifications:** Must a user continue to access their recipient-owned
   notifications after switching organizations? Should `device_tokens` remain
   globally keyed by token with cross-user reassignment on registration?
3. **Both:** What organization-deletion and retention behavior is required?

The full question numbers are in
[owner-decisions.md](../owner-decisions.md#d-01-billing-svc-and-d-02-email-worker-notification-svc-tenant-isolation).
Recommend recording email and notification as **two separate decisions**: their
ownership models and consequences differ.

## Evidence and table-by-table recommendations

### email-worker

The five email-worker migrations define no RLS policy. The worker's key tables do
not carry an organization identifier:

| Table | Current evidence | RLS recommendation | Required application/system scope |
|---|---|---|---|
| `email_consumed` | Primary/dedup key is `(event_id, recipient_id)`; `recipient_id` is overloaded across user, invitation, and event identifiers. Claim and reaper queries operate globally by those keys/state. | **Not appropriate as-is.** There is no reliable row organization to predicate on or backfill. | Grant only to the worker. Preserve global dedup semantics. Validate the event's organization against the identity returned by auth-svc before sending. Where claim ordering requires claiming first, keep the claim explicitly global and test release/retry behavior; do not assign it an org from the overloaded ID. Reaper and retention remain explicit system operations. |
| `mail_transport` | Keyed by `mail_id`; `covered_envelopes` can contain recipient email addresses. Reads/writes are by mail ID and first-decision-wins. No org column or proven organization lookup exists for old rows. | **Not appropriate as-is.** Adding RLS without trustworthy attribution would invent ownership and could break redelivery. | Restrict to the worker and minimize retention/access to email-address data. For new rows, an approved redesign may add validated `org_id` from the outbound event; historical rows must stay in a documented system scope or be expired, not guessed from email addresses. |

The source confirms the concrete claim and send order in
[relay_consumer.py](../../../../services/email-worker/app/relay_consumer.py):
the relay claims the `(event_id, recipient_id)` pair before `_send_for_event`
checks `event.orgId == recipient.orgId`; that current claim is a global dedup
record, not an org-attributed row. Send-time checks also reject unverified,
invalid, or inactive recipients. `mail_transport` queries are by `mail_id`.
Historical rows in neither table can be safely assigned an org from their current
schema. Do not add a synthetic org based on a UUID, recipient address, or guessed
event relationship.

Concrete current query shapes are:

```sql
INSERT INTO email_consumed (event_id, recipient_id, state, owner)
VALUES ($1, $2, 'pending', 'relay')
ON CONFLICT (event_id, recipient_id) DO NOTHING;

SELECT event_id, recipient_id FROM email_consumed
WHERE state = 'pending' AND owner = 'relay' AND consumed_at < $1;

SELECT transport, covered_envelopes FROM mail_transport WHERE mail_id = $1;

INSERT INTO mail_transport (mail_id, transport, covered_envelopes)
VALUES ($1, $2, $3) ON CONFLICT (mail_id) DO NOTHING;
```

These are global coordination-key queries, not organization-filtered queries.
The first two use the `email_consumed` primary key and relay owner/state; the
last two use `mail_transport.mail_id`. Neither key proves organization ownership.

**Email recommendation:** classify these two tables as worker-only operational
state, not tenant-owned records, for the current schema. Retain the send-time
identity/organization checks, restrict database grants, add explicit retention,
and validate events before creating state where doing so preserves retry semantics.
If the owner requires an RLS barrier, choose a redesigned schema with trusted
organization attribution for new records and a separate, bounded policy for legacy
rows; do not pretend a simple `org_id` backfill is possible.

### notification-svc

Seven notification migrations define no RLS policy. The existing behavior is
recipient-keyed, not strictly organization-keyed:

| Table | Current evidence | RLS recommendation | Required application/system scope |
|---|---|---|---|
| `notifications` | Has both `org_id` and `recipient_id`; API reads/marks by recipient. A database test explicitly verifies that the recipient can mark a notification read after switching organizations. | If RLS is approved, key the user-facing policy to verified `recipient_id`/user identity, **not** active `org_id`. An org-only policy breaks tested behavior. | Keep recipient predicates on user operations. Keep `org_id` for organization filters, purge, and audit. |
| `device_tokens` | Has org/user/device fields, but `token` is globally unique. `Register` upserts on token conflict and rewrites `org_id` and `user_id`; invalid-token deletion is by token; org purge is by org. | A user-keyed policy can protect normal reads/writes. It cannot safely express the current global token-conflict reassignment or service-wide invalid-token cleanup without a separate system operation. | Keep writes bound to verified user/org claims. Owner must decide whether cross-user reassignment remains; if retained, encapsulate it in a narrowly authorized operation. Keep FCM invalid-token cleanup and org purge system-scoped. |
| `outbox` | Migration `003_outbox_org_purge.sql` adds/backfills `org_id` from event payloads so org purge can remove unpublished events. | Tenant RLS on rows with validated `org_id` is appropriate for any tenant-facing access; not for the publisher. | Publisher and org-deletion purge use a narrow system worker/function. Validate payload-to-column org consistency. |
| `consumed_events` | Global event idempotency key; no org column. | No tenant RLS without a separately designed ownership model. | Consumer-only system scope. |

Evidence includes
[read_notification_db_test.go](../../../../services/notification-svc/internal/httpapi/read_notification_db_test.go),
[store.go](../../../../services/notification-svc/internal/push/store.go), and
[003_outbox_org_purge.sql](../../../../services/notification-svc/internal/db/migrations/003_outbox_org_purge.sql).

**Notification recommendation:** preserve recipient-owned cross-org access unless
the product owner explicitly approves a behavior change. If adding RLS, use a
verified user identity policy and explicit system operations for outbox publishing,
purge, and FCM invalid-token cleanup. Separately decide whether globally keyed
device tokens may transfer to a different authenticated user.

## Alternatives and security implications

| Alternative | Consequence |
|---|---|
| Keep worker operational tables global, narrowly granted (**recommended for current email schema**) | Avoids false ownership/backfill; application checks and worker isolation remain critical. Email addresses in `mail_transport` need strict access and retention. |
| Add tenant columns and RLS after trusted attribution | Stronger database defense for future rows; requires schema/worker redesign and a policy for historical rows that cannot be attributed. |
| Accept current application-only isolation without hardening | Least migration effort, but keeps broad query/role mistakes as the only barrier. Not recommended without a named, time-bounded owner acceptance. |
| Make notifications org-keyed | Changes established cross-org recipient behavior; can hide existing notifications after an org switch. Requires product approval and a deliberate data migration. |

## Migration impact, approval, and required tests

**Owner approval required:** D-02 questions 8–12. Record separate answers for
email and notification; specifically decide whether recipient-visible notifications
survive org switching, whether device-token reassignment remains, and how email
historical rows and org deletion are handled. No ownership may be inferred for
legacy rows from fields that do not encode it.

After approval, test:

- Real PostgreSQL roles/RLS with missing, wrong, and valid user/org contexts.
- Email duplicate claims, rebalance/reaper races, validation-before-claim behavior,
  retry/DLQ transitions, outbound transport decisions, and suppression of cross-org,
  inactive, or unverified recipients.
- Notification cross-org recipient behavior, forged recipient IDs, device-token
  reassignment policy, invalid FCM token cleanup, outbox publishing, and org purge.
- Retention and deletion with old/unattributable email rows; prove no false org
  backfill.
- Differential behavior against legacy Go/Python paths, plus Kafka and FCM
  integration where applicable.

**Services unblocked by approval:** email-worker data-access model and
notification-svc data-access model independently. Neither approval implies
deployment readiness.

## Rust implementation implications (email-worker and notification-svc are NOT_STARTED)

- **email-worker:** the claim (`email_consumed`) happens before the org check and uses a global key; a Rust port must preserve claim,
  reaper, release and retry semantics and so needs `bliss-db` system scope for those tables. Adding tenant scope would change
  behaviour and cannot be backfilled for historical rows.
- **notification-svc:** user-facing reads are recipient-keyed and must keep working after an organization switch. A recipient-keyed
  policy needs a user-scoped context; `bliss-db` documents the `app.user_id` GUC convention, but whether its `Tenant` API binds it must
  be verified before a policy depends on it. Device-token reassignment and invalid-token cleanup must stay explicit system operations.
- The Kafka consumers use `consumed_events`-style global idempotency keys that no tenant policy can express (see tables above).

## Decision form (owner to complete)

Record **two separate decisions**.

| # | Service | Decision | Options | Recommended | Owner answer |
|---|---|---|---|---|---|
| 1 | email-worker | Classification of `email_consumed`, `mail_transport` | worker-only operational state (global, narrow grants) / redesign with trusted org attribution for new rows | worker-only operational state | |
| 2 | email-worker | Retention for `mail_transport` (contains recipient addresses) | owner states period | a defined, short retention | |
| 3 | email-worker | Historical rows | keep in system scope or expire; never guess an org | keep or expire, no backfill | |
| 4 | notification-svc | Cross-org recipient access | preserve recipient-owned access after org switch / make notifications org-keyed | **preserve** (current, tested behaviour) | |
| 5 | notification-svc | `device_tokens` globally keyed token with cross-user reassignment | keep / forbid reassignment | owner decides; if kept, a narrow authorised operation | |
| 6 | both | Organization deletion behaviour and retention | purge scope per table | owner decides | |

Unblocked by an answer: email-worker and notification-svc data-access models, independently. Neither implies deployment readiness.
