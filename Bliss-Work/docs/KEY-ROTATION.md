# Key & Secret Rotation Runbook

How to rotate every secret/key in the system. See [SECURITY.md](./SECURITY.md)
for the crypto architecture and [OPERATIONS.md](./OPERATIONS.md) for env/secret
injection.

**Last verified:** 2026-12-30 against the tree: the internal-token variable-to-service mapping and file paths in §5 (each handler/config file exists and reads its named variable), `/internal/keys/rotate/{org_id}` in `services/auth-svc/app/routes/internal.py`, `JWT_KID_PREVIOUS`/`JWT_PUBLIC_KEY_PATH_PREVIOUS` in `services/auth-svc/app/security/keys.py`, `scripts/rewrap-crypto-keys.py`, the Vault Transit key name `taskboard-dek` (`.env.example`), and `WS_GATEWAY_PUSH_*` names in `.env.prod.example`. Procedures were not executed; nothing here has been rotated or tested against production.

## 1. Data Encryption Key (DEK) — per org, per service

Each org has a DEK per service DB, wrapped in
`org_keys` (corrected 2026-12-30: was "authdb/taskdb/messagingdb"; `org_keys` is created by migrations in the auth, task, messaging, integrations and telemetry services — five databases). Rotation is **lazy**: a new generation (`key_version`) is created and
the old one retired; existing ciphertext keeps decrypting via its embedded
`key_version`, only new writes use the new DEK.

```sh
# Rotate authdb's DEK for an org (internal, shared-secret auth — see §5 for
# why this is AUTH_INTERNAL_TOKEN specifically, not a single shared token):
curl -s -X POST "http://localhost:8001/internal/keys/rotate/<ORG_ID>" \
     -H "X-Internal-Token: $AUTH_INTERNAL_TOKEN"
# -> {"orgId":"...","oldVersion":1,"newVersion":2}
```

- Repeat per service DB to fully rotate an org (task-svc / messaging-svc expose
  the same `Cryptor.rotate_dek` / `RotateDEK` capability; add an equivalent
  internal route there if you rotate those DBs routinely).
- **Optional re-encryption:** lazy rotation leaves old rows under the old DEK. To
  force every row onto the new DEK, run a backfill that re-writes each encrypted
  column (decrypt→encrypt) after rotation, then the old `org_keys` row can be
  deleted. Without it, keep the retired row so old rows stay readable.
- **Crypto-shred (GDPR erasure):** `DELETE FROM org_keys WHERE org_id = '<ORG>'`
  in a service DB makes that org's encrypted columns permanently unreadable.

## 2. Key Encryption Key (KEK)

- **Vault Transit (prod):** the KEK lives in Vault and never leaves it. Rotate it
  with `vault write -f transit/keys/taskboard-dek/rotate`. Vault's ciphertext is
  self-versioning (`vault:vN:...`), so previously wrapped DEKs keep unwrapping;
  optionally `transit/rewrap` the stored `wrapped_dek` values onto the new KEK
  version. No app change.
- **Dev (Argon2id passphrase):** changing `DATA_MASTER_PASSPHRASE`/`DATA_MASTER_SALT`
  changes the KEK and makes existing `org_keys` unwrappable — only do this on a
  fresh/wiped DB, or re-wrap every DEK first. Dev only; prod uses KMS.

## 3. Blind-index key (`DATA_BLIND_INDEX_KEY`)

Load-bearing for email login. Rotating it requires recomputing `users.email_bidx`
for every user (decrypt `email_enc` → `HMAC` with the new key) **and
`identities.email_bidx`** — the column `/auth/login` actually looks the account up
by. `scripts/rewrap-crypto-keys.py` does both; the integrations-svc blind indexes
(`integration_connections.external_account_id_bidx`,
`provider_identities.external_handle_bidx`, `provider_activity.external_id_bidx`)
are NOT recomputed by it. Treat like the
JWT signing key; do not rotate casually.

## 4. JWT signing key (Ed25519) — zero-downtime dual-kid

Already supported via `JWT_KID`/`JWT_PUBLIC_KEY_PATH_PREVIOUS`/`JWT_KID_PREVIOUS`
(see OPERATIONS.md): publish both kids in JWKS, switch signing to the new key,
wait out the access-token TTL + verifier JWKS cache, then retire the old key. All
existing access tokens expire within the TTL.

## 5. Internal service-to-service secrets (six per-callee tokens)

There is no longer a single shared `TB_INTERNAL_TOKEN`. Each exposing service
validates its own independent secret against its own env var (see
`docs/AUTH_AUTHZ_REMEDIATION_PLAN.md`, Phase 2):

| Var | Validated by |
|---|---|
| `AUTH_INTERNAL_TOKEN` | auth-svc (`app/routes/internal.py`) |
| `TASK_INTERNAL_TOKEN` | task-svc (`app/routes/tasks_write.py`) |
| `MESSAGING_INTERNAL_TOKEN` | messaging-svc (`internal/api/internal_delivery.go`) |
| `WS_GATEWAY_INTERNAL_TOKEN` | ws-gateway (`internal/server/push.go` / config) |
| `INTEGRATIONS_INTERNAL_TOKEN` | integrations-svc (`app/routes/internal.py`) |
| `STICKY_INTERNAL_TOKEN` | sticky-relay (`internal/config/config.go`) |
| `BILLING_INTERNAL_TOKEN` | **none (billing-svc decommissioned)** — no deployed service reads it; remove it from `.env.prod` once the decommission sequence in [`billing/BILLING_SVC_DECOMMISSIONING_REPORT.md`](billing/BILLING_SVC_DECOMMISSIONING_REPORT.md) is complete |

`/internal/push` additionally needs a signed credential (not a shared secret):
Ed25519 keypairs `WS_GATEWAY_PUSH_SIGNING_KEY` (private, only on the calling
process) and `WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC` /
`WS_GATEWAY_PUSH_VERIFY_KEY_GATEWAY_PEER` (public, on the gateway). Only needed
for a routed or multi-gateway deployment; see
*Generating the keys* below for generation and this section for rotation. There is one
key per role (no overlap window is supported), so a rotation is a short outage of
that role's pushes, and what is lost differs by role:

* `delivery-svc` pushes carry events that are also in the replay outbox; a push
  rejected during the roll is recovered when the recipient reconnects or resyncs.
* `gateway-peer` pushes carry presence and call/RTC signalling (`call.invite`,
  `rtc.*`, `presence.*`). These are **never** in the outbox and are best-effort: during
  the roll, cross-node calls and presence are dropped. Every gateway node holds the
  peer private seed, so rotating it means rolling **all** nodes; do it in a quiet
  window. Treat a suspected compromise of a gateway host as a reason to rotate both
  roles at once.
* The private seeds must NOT go in the shared `.env.prod`: every service reads it,
  and `docker-compose.prod.yml` has no per-service secret scaffold for these two
  variables yet (the same variable name needs a different value on `delivery-svc` and
  on the gateways). Add that wiring before enabling routed mode.

Rotate one at a time via the secret manager (`openssl rand -hex 32` for a new
value). **Which containers you must roll depends on how the secrets are
currently wired**, per the dated addendum in Phase 2 of
`AUTH_AUTHZ_REMEDIATION_PLAN.md`: the isolated design (each service's
`docker-compose.prod.yml` entry naming only the secrets it actually needs) was
reverted, and today all six values live in the single shared `.env.prod`,
injected into every application service via the `x-svc-defaults` `env_file:`
anchor. Until that isolation is re-established, rotating any one token means
redeploying **every** service that inherits `.env.prod` — not just the
exposing service and its confirmed callers, even though only the confirmed
callers actually send that particular value.

Each internal endpoint fails closed (rejects all) if its own token env var is
unset, and uses constant-time comparison (`internal_token_matches` in
`services/shared/internal_auth` for the Python services, `Matches` in
`services/shared/internalauth` for the Go ones), so a brief mismatch window
during rotation only rejects internal calls (safe to retry) — never accepts
an attacker.

### Generating the push signing keys

Moved here from the former `WEBSOCKET_PHASE2_REMEDIATION.md` §1.5 (`git show 8e2fe50a:Bliss-Work/docs/WEBSOCKET_PHASE2_REMEDIATION.md`). Nothing here has been run against production; the recipe was checked against the gateway's real key parsers. One Ed25519 keypair per calling role; the **public** half goes to the gateways, the **private** 32-byte seed only to the signing process:

```
openssl genpkey -algorithm ed25519 -out role.pem
openssl pkey -in role.pem -outform DER | tail -c 32 | base64          # seed   -> WS_GATEWAY_PUSH_SIGNING_KEY
openssl pkey -in role.pem -pubout -outform DER | tail -c 32 | base64  # public -> WS_GATEWAY_PUSH_VERIFY_KEY_<ROLE>
```

| Variable | Set on | Value |
|---|---|---|
| `WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC` | every gateway | public key of the delivery-svc keypair |
| `WS_GATEWAY_PUSH_VERIFY_KEY_GATEWAY_PEER` | every gateway | public key of the gateway-peer keypair |
| `WS_GATEWAY_PUSH_SIGNING_KEY` | `delivery-svc` (delivery-svc keypair) and each gateway node (gateway-peer keypair) | **private seed** |
| `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH` | gateways, only while migrating | leave unset |

Compose injects `.env.prod` into every application service, so **the private seeds must not go in that shared file** — use an env file or secret mounted only into `delivery-svc` and the gateway nodes (`.env.prod.example` says so). The public keys are safe in the shared file. `docker-compose.prod.yml` has no per-service scaffold for this yet; add it before enabling routed mode.

## 6. Database passwords (`*_DB_PASSWORD`)

`ALTER ROLE <svc>_user WITH PASSWORD '<new>'`, update the secret + the service's
`*_DATABASE_URL`, roll the service.
