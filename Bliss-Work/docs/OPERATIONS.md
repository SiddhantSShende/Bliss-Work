# Task-Board — Operations Runbook

## Purpose and scope

Production operations for the Task-Board stack: secret injection, edge TLS and scaling, database roles, JWKS rotation,
Kafka/Redis hardening, host firewall/SSH, WAF, mail, quick checks (§1–§10), and call recording (§11, merged from
RECORDING.md). **Section numbers §1–§10 are cited from code and compose comments; do not renumber** (see "Citation
check" at the end). This complements the deployment manifests:

- **`docker-compose.prod.yml`** — single prod host / small scale.
- **Helm chart** — real horizontal scale, HA, rolling deploys on Kubernetes. **Corrected 2026-12-30: no Helm chart exists in this repository** (it was deleted in commit `3bcc7778`; see `../INFRASTRUCTURE.md`). Treat every "Helm path" mention below as a design to rebuild, not an available deployment.

Services (original six): `auth-svc` (8001), `task-svc` (8002), `email-worker` (Kafka consumer,
no HTTP), `notification-svc` (8003), `messaging-svc` (8004), `ws-gateway` (8080 in the network; host 8090 in dev).
Each HTTP service exposes `/healthz` (liveness) and `/readyz` (readiness);
`email-worker` has neither (liveness = process up).

**Inventory as of 2026-12-30** (ports from `docker-compose.yml`/`docker-compose.prod.yml`): also `integrations-svc` (8005), `telemetry-svc` (8006), `graph-gw` (8007), `sticky-svc` (8008), `sticky-relay` (no HTTP API; metrics port), `doc-converter` (9000, isolated `converter` network), `delivery-svc` (compose profile `routed`), `region-bridge` (profile `crossregion`), plus LiveKit, coturn, ClamAV and the observability stack. `billing-svc` is **decommissioned** (not in compose/deploy; `BILLING_INTERNAL_TOKEN` in §1's table is obsolete — `.env.prod.example` says no service reads it). **Known stale body statements, corrected here instead of inline** (body edits were outside the scope of this accuracy pass): (a) §2 says prod runs the WAF build with `Caddyfile.waf`; prod mounts `infra/caddy/Caddyfile.internal` (see "Known limitations" below); (b) §2 "`max_connections=200`" — the prod compose Postgres now runs `max_connections=1000` (2026-12-05 capacity-limits removal) while `docker-compose.prod.yml` comments still budget against 200; (c) Helm references in §2 and §5 (see above).

---

## 1. Secret injection

**Never commit secrets.** `.env`, `*.local`, and `keys/*.pem` are gitignored.
`docker-compose.prod.yml` reads everything from `.env.prod` (also never
committed). In a real deployment, source secrets from a manager rather than a
file on disk:

| Platform              | Mechanism                                                                 |
| --------------------- | ------------------------------------------------------------------------- |
| HashiCorp Vault       | `vault agent` / Vault Secrets Operator renders `.env.prod` or env at boot. |
| AWS / GCP / Azure     | Secrets Manager / Secret Manager / Key Vault → injected at task start.     |
| Kubernetes            | **External Secrets Operator** syncs the manager → a `Secret`; mount as env.|
| Plain Docker host     | Lock down `.env.prod` to `chmod 600`, root-owned; prefer `docker secret`.  |

Rule of thumb: the secret should land in process env / a tmpfs file at runtime,
never in an image layer, git, or a world-readable file.

### Required production env (differs from dev)

| Variable                                   | Dev value            | Production requirement                                            |
| ------------------------------------------ | -------------------- | ---------------------------------------------------------------- |
| `COOKIE_SECURE`                            | `false`              | **`true`** — refresh cookie is TLS-only (auth-svc warns if false).|
| `COOKIE_SAMESITE`                          | `lax`                | `lax` if web + auth share a registrable domain; `none` cross-site.|
| `AUTH_`/`TASK_`/`MESSAGING_`/`WS_GATEWAY_`/`INTEGRATIONS_`/`STICKY_`/`BILLING_INTERNAL_TOKEN` | `CHANGE_ME_*` placeholders | **Real high-entropy secrets** (≥32 random bytes each, all different). One per exposing service; the single shared `TB_INTERNAL_TOKEN` no longer exists (see `KEY-ROTATION.md`, `.env.prod.example`).|
| `POSTGRES_PASSWORD`                        | `taskboard_dev_pw`   | Real superuser password (init/admin only).                       |
| `AUTH_DB_PASSWORD` … `EMAIL_DB_PASSWORD`   | —                    | One real password per per-service role (see §3).                 |
| `*_DATABASE_URL`                           | shared `taskboard`   | Per-service least-priv users + `sslmode=require` (see §3).        |
| `REDIS_PASSWORD`                           | (none)               | Real password — Redis is shared on the network.                  |
| `JWT_KID`                                  | `dev-ed25519-1`      | A real, rotated key id (see §4).                                  |
| `WEB_ORIGIN` / `INVITE_BASE_URL`           | `localhost:5173`     | Public HTTPS origin, e.g. `https://app.example.com`.             |
| `DOMAIN` / `ACME_EMAIL`                    | —                    | Public DNS name + contact for Caddy ACME TLS.                    |
| `REPLICATION_FACTOR`                       | `1`                  | `3` on a multi-broker Kafka cluster (see §5).                    |

Generate strong secrets: `openssl rand -base64 48` (or `-hex 32`).

---

## 2. TLS / reverse proxy (edge)

Caddy is the only host-exposed service (80/443). It terminates public TLS and
proxies to internal services by name. **Point a public DNS A/AAAA record for
`${DOMAIN}` at the host** so Caddy's ACME HTTP-01 challenge can issue certs.
Persist the `caddy_data` volume — it holds issued certs and the ACME account.
For a private CA / pre-issued certs, swap the global `email` line for per-site
`tls /etc/caddy/cert.pem /etc/caddy/key.pem`.

The prod `caddy` service runs a **custom WAF-enabled build** by default
(`infra/caddy/Dockerfile`, Caddyfile `infra/caddy/Caddyfile.waf`) — see **§8**
for the OWASP-CRS WAF. To run a plain edge (e.g. a managed WAF in front), swap
to `image: caddy:2.8-alpine` + the stock `infra/caddy/Caddyfile`.

### Load balancing and scaling out

Caddy is also the load balancer. It does not hold a list of backend addresses:
each `reverse_proxy` resolves a **compose service name** on a 10s timer
(`dynamic a` in `infra/caddy/Caddyfile*`), and Docker's embedded DNS answers
that name with the address of every container behind it. Requests are then
spread with `least_conn`.

`docker-compose.prod.yml` runs **two replicas** of each stateless HTTP service
(`auth-svc`, `task-svc`, `notification-svc`, `messaging-svc`,
`integrations-svc`, `telemetry-svc`). To add capacity for a busy period ([WRITE] — changes the running fleet):

```bash
docker compose -f docker-compose.prod.yml up -d --scale task-svc=4
```

No edge config change and no reload — the new containers start taking traffic
within ~10s. Scaling back down is the same command with a lower number.

Three limits to know before turning the dial:

- **Postgres connection slots are the real ceiling.** Each replica of a service
  opens up to 10 backends, so the fleet costs `10 x replicas` per service
  against `max_connections=200`. Two replicas each = 128 in use. Past roughly
  four each you need PgBouncer, which means the Helm path — see
  `INFRASTRUCTURE.md`.
- **`ws-gateway` is not `--scale`-able.** Each gateway publishes
  `WS_ADVERTISE_ADDR` to Redis as "how to reach the node holding this socket",
  and in compose that is the service name — which under replicas resolves to all
  of them, so a cross-node push lands on a gateway that does not hold the
  socket. Broadcast fan-out also keys each gateway's Kafka group to its
  hostname, which churns on every recreate. A gateway fleet means
  `WS_FANOUT_MODE=routed` plus `delivery-svc` (compose profile `routed`) and a
  per-replica advertise address. Cross-node pushes are authenticated with signed
  credentials: a fleet (or `delivery-svc`) needs `WS_GATEWAY_PUSH_SIGNING_KEY` on
  each caller and the matching `WS_GATEWAY_PUSH_VERIFY_KEY_*` on the gateways, or
  the gateways reject every push — see `docs/KEY-ROTATION.md` §5 (*Generating the push signing keys*).
- **Health checking at the edge is passive**, because Caddy does not actively
  probe dynamically-resolved upstreams. A replica is ejected after two failures
  and retried 30s later, and a request that hits a refused connection is
  re-dispatched to another replica rather than returned as a 502. `/readyz`
  still gates compose dependency ordering; it is simply no longer polled by
  Caddy.

### In-transit TLS everywhere (not just the edge)

Public TLS stops at Caddy; this stack ALSO encrypts the **internal** hops so a
compromised co-tenant or a packet capture on the Docker bridge can't read
credentials or row/message data:

| Hop                         | Mechanism                                  | Section |
| --------------------------- | ------------------------------------------ | ------- |
| Browser/desktop → Caddy     | ACME TLS (Let's Encrypt) + HSTS            | this §  |
| App services → Postgres     | `ssl=on` + client `sslmode=verify-full`    | §3      |
| ws-gateway/worker → Redis   | `requirepass` (+ `rediss://` TLS, caveats) | §6      |
| Producers/consumers → Kafka | PLAINTEXT (dev parity); SASL_SSL for prod  | §5      |

*(The Section column previously said §7 for Redis and §6 for Kafka; those were stale and are corrected to the real
section numbers, Redis = §6, Kafka = §5.)*

**Dev parity note:** the dev `docker-compose.yml` intentionally stays plaintext
(`sslmode=disable`, no Redis password, Kafka PLAINTEXT). Every hardening below is
**prod-only** and lives in `docker-compose.prod.yml` / `.env.prod` — the running
dev stack is untouched.

---

## 3. Per-service database roles (least privilege)

`infra/postgres/init/02-create-roles.sh` creates one login role per database
(`auth_user`→`authdb`, `task_user`→`taskdb`, `messaging_user`→`messagingdb`,
`notification_user`→`notificationdb`, `email_user`→`emaildb`; the script also creates `integrations_user`,
`telemetry_user`, `sticky_user` and `billing_user` — added after this runbook was written, checked 2026-12-04 against
the script; passwords come from the matching `*_DB_PASSWORD` variables). Each can connect
to **only its own database**; `CONNECT` is revoked from `PUBLIC`. Passwords come
from `*_DB_PASSWORD` env vars (psql variables) — not hardcoded.

After first init, point each service's `*_DATABASE_URL` at its own user and
**verify-full TLS** (encrypt + validate the server cert + match the hostname):

```
AUTH_DATABASE_URL=postgresql://auth_user:${AUTH_DB_PASSWORD}@postgres:5432/authdb?sslmode=verify-full&sslrootcert=/etc/ssl/db/ca.crt
TASK_DATABASE_URL=postgresql://task_user:${TASK_DB_PASSWORD}@postgres:5432/taskdb?sslmode=verify-full&sslrootcert=/etc/ssl/db/ca.crt
MESSAGING_DATABASE_URL=postgres://messaging_user:${MESSAGING_DB_PASSWORD}@postgres:5432/messagingdb?sslmode=verify-full&sslrootcert=/etc/ssl/db/ca.crt
NOTIFICATION_DATABASE_URL=postgres://notification_user:${NOTIFICATION_DB_PASSWORD}@postgres:5432/notificationdb?sslmode=verify-full&sslrootcert=/etc/ssl/db/ca.crt
EMAIL_DATABASE_URL=postgres://email_user:${EMAIL_DB_PASSWORD}@postgres:5432/emaildb?sslmode=verify-full&sslrootcert=/etc/ssl/db/ca.crt
```

The superuser (`POSTGRES_USER`) is reserved for init/migrations/admin only —
application traffic must use the per-service users. These roles are created only
on a **fresh** data directory (empty `pgdata`); to apply them to an existing DB,
run the SQL manually as the superuser.

### Postgres in-transit TLS (server side)

The prod `postgres` service runs with `ssl=on` and a server cert/key + CA bundle
mounted at `/etc/postgres/certs` (`docker-compose.prod.yml` `command:` +
`volumes:`), TLSv1.2 floor. The CA is also mounted **read-only into every app
service** at `/etc/ssl/db/ca.crt` — which is the `sslrootcert` path above.

**Driver support (no code change needed):** both DB drivers in this stack parse
the libpq `sslmode` / `sslrootcert` query params straight from the DSN —
`pgx` (messaging-svc, notification-svc) and `asyncpg` via SQLAlchemy (auth-svc,
task-svc, email-worker). `verify-full` additionally checks the cert hostname, so
the server cert's CN/SAN MUST be `postgres` (the helper script sets this).

#### Generating the certs

```bash
# [WRITE] Self-signed CA + Postgres server cert (CN/SAN = postgres). dev/staging:
scripts/gen-db-certs.sh
# verify:
openssl verify -CAfile infra/postgres/certs/ca.crt infra/postgres/certs/server.crt
```

Outputs `infra/postgres/certs/{ca.crt,ca.key,server.crt,server.key}` (gitignored).
Keep `ca.key` offline (or delete it) — it can mint trusted server certs.

> **`server.key` must be `0600` and owned by uid 70.** The bind mount passes the
> host uid straight into the container, and Postgres refuses to start on anything
> else:
>
> | ownership | result |
> |---|---|
> | `70:70` mode `600` | ✅ starts |
> | `1000:1000` mode `600` | ❌ `FATAL: private key file … must be owned by the database user or root` |
> | `root:root` mode `600` | ❌ passes the ownership check, then `could not load private key file: Permission denied` |
>
> `gen-db-certs.sh` sets this, but **anything that rewrites ownership across the
> repo** (a broad `chown -R`, an rsync, a restore from backup) silently breaks it.
> It is a *dormant* failure: Postgres reads the key only at startup, so a running
> server keeps serving and the box only falls over at the next restart, deploy, or
> reboot — potentially weeks later, and nowhere near the change that caused it.
> Check it whenever certs or repo permissions are touched:
>
> ```bash
> ls -ln infra/postgres/certs/server.key   # want: -rw------- 1 70 70
> sudo chown 70:70 infra/postgres/certs/server.key && sudo chmod 600 $_   # [WRITE]
> ```

**Real production:** do NOT ship a self-signed CA. Use a **managed Postgres**
(RDS / Cloud SQL / Azure DB — download their CA bundle and mount it as
`/etc/ssl/db/ca.crt`; server cert/key are managed for you, so you can drop the
`postgres` service entirely and point the URLs at the managed host), or your
**org PKI / cert-manager / Vault PKI** to issue the server leaf with the org root
as the CA. In all cases only `ca.crt` is mounted into the app services; the
server key never leaves the DB host.

---

## 4. Ed25519 keypair + JWKS key rotation

`auth-svc` signs access tokens with an Ed25519 private key and publishes the
matching public key at `/.well-known/jwks.json`, tagged with `JWT_KID`. Other
services fetch and cache the JWKS (5 min TTL) and verify tokens by the `kid` in
the token header. The verifier already force-refreshes the JWKS on an **unknown
`kid`** (`auth-svc/app/security/auth_dep.py`), which is what makes overlap-free
rotation possible.

### Provisioning keys (per environment)

`keys/*.pem` is **gitignored and MUST be provisioned per environment** — never
ship the dev keypair to prod. For a new environment, generate a fresh pair.
For an existing production environment or recovery, restore its existing pair
from the trusted backup or secret manager; do not generate a replacement:

```bash
# private (PKCS#8) + public (SubjectPublicKeyInfo) PEM
# [WRITE] — new environments only
openssl genpkey -algorithm ed25519 -out keys/ed25519_private.pem
openssl pkey -in keys/ed25519_private.pem -pubout -out keys/ed25519_public.pem
chown 10001:10001 keys/ed25519_private.pem
chmod 600 keys/ed25519_private.pem
```

The owner uid must match auth-svc's non-root container uid (`10001`); otherwise
the process cannot read the mode-`0600` private key from the bind mount.

Mount these read-only into `auth-svc` (the compose file already does
`./keys:/keys:ro`) or, better, inject them from the secret manager (§1).

### Rotation procedure (overlapping JWKS publication)

Access tokens are short-lived (`JWT_ACCESS_TTL_SECONDS`, default 300s / 5
minutes), so a full rotation is bounded by one access-token TTL plus the JWKS
cache TTL (~5 min).

> **Updated 2026-12-04 from the tree** (`services/auth-svc/app/security/keys.py`): `jwks()` now publishes the current
> key **plus an optional previous key** when both `JWT_PUBLIC_KEY_PATH_PREVIOUS` (path to the OLD Ed25519 *public*
> PEM) and `JWT_KID_PREVIOUS` (its `kid`) are set — so no second `auth-svc` instance or code change is needed. The
> earlier version of this note said the shipped service served a single `kid` and that overlap required a second
> instance or a `keys.py::jwks()` change; that is no longer accurate. Not exercised in this consolidation.

1. **Generate** a new keypair with a NEW `kid` (e.g. `prod-ed25519-2`). Do not
   delete the old key yet.
2. **Publish both** public keys in the JWKS (new + old `kid`): deploy the new private key as
   `JWT_PRIVATE_KEY_PATH` / `JWT_KID` and set `JWT_PUBLIC_KEY_PATH_PREVIOUS` + `JWT_KID_PREVIOUS` to the old public
   key. Confirm `/.well-known/jwks.json` lists both.
3. **Bump `JWT_KID`** on `auth-svc` to the new `kid` and restart it. From now on
   new tokens are signed with the new key; tokens already issued under the old
   `kid` still verify because the old public key is still published.
4. **Wait out the overlap**: at least `JWT_ACCESS_TTL_SECONDS` + JWKS cache TTL
   (default 300 s + ~5 min ≈ 10 min; the original text said "≈ 15 + 5 min", which does not match the 300 s default —
   scale it if `JWT_ACCESS_TTL_SECONDS` is changed) so every old-`kid` token has expired and every verifier has
   refreshed its JWKS.
5. **Retire the old key**: remove the old `kid` from the JWKS (unset the two `*_PREVIOUS` variables) and delete the old
   private key from `keys/` / the secret manager.

Same procedure for an emergency revocation (suspected key compromise), but skip
the wait and accept that already-issued tokens are invalidated immediately.

---

## 5. Kafka — topics, replication & SASL_SSL

### Topic sizing

`infra/kafka/create-topics.sh` is env-driven:

- `REPLICATION_FACTOR` — **dev `1`; set `3` in prod.** RF cannot exceed the
  number of live brokers, so RF≥3 requires a **multi-broker** cluster (managed
  MSK/Confluent/Redpanda, or the Helm chart's Kafka StatefulSet). The
  single-broker Kafka in `docker-compose.prod.yml` is RF=1 and is **not** HA —
  run Kafka externally for production durability.
- `TOPIC_PARTITIONS` — baseline parallelism (default 12).
- `NOTIFICATION_PARTITIONS` — the high-fan-out `notification.events.v1` hot path;
  set **200+** in prod for consumer parallelism. (Verified 2026-11-26: the prod `kafka-init` service passes only `TOPIC_PARTITIONS`/`REPLICATION_FACTOR`, so a `NOTIFICATION_PARTITIONS` value in `.env.prod` is **not applied** and the topic is created with the baseline count; this is a configuration gap, not a documentation choice.) Partitions can be increased
  online but never decreased — size up front.

### In-transit encryption + auth (SASL_SSL)

**Dev uses PLAINTEXT** (matches dev parity); the bundled single broker in
`docker-compose.prod.yml` is ALSO PLAINTEXT and is **not** the recommended prod
bus. For production, run an **external / multi-broker** cluster with a
**SASL_SSL** listener (TLS on the wire + SASL credential auth):

```
# Broker side (managed: configure in the MSK/Confluent/Redpanda console;
# self-hosted/Strimzi: set on the broker). Equivalent apache/kafka env:
KAFKA_LISTENERS=SASL_SSL://:9092,CONTROLLER://:9093
KAFKA_ADVERTISED_LISTENERS=SASL_SSL://<broker-host>:9092
KAFKA_INTER_BROKER_LISTENER_NAME=SASL_SSL
KAFKA_LISTENER_SECURITY_PROTOCOL_MAP=CONTROLLER:PLAINTEXT,SASL_SSL:SASL_SSL
KAFKA_SASL_ENABLED_MECHANISMS=SCRAM-SHA-512
KAFKA_SASL_MECHANISM_INTER_BROKER_PROTOCOL=SCRAM-SHA-512
KAFKA_SSL_KEYSTORE_LOCATION=…  KAFKA_SSL_KEYSTORE_PASSWORD=…
KAFKA_SSL_TRUSTSTORE_LOCATION=…  KAFKA_SSL_TRUSTSTORE_PASSWORD=…
```

```
# Client side (in .env.prod — the producers/consumers):
KAFKA_BROKERS=<broker-host>:9092
KAFKA_SECURITY_PROTOCOL=SASL_SSL
KAFKA_SASL_MECHANISM=SCRAM-SHA-512
KAFKA_SASL_USERNAME=…   KAFKA_SASL_PASSWORD=…
KAFKA_SSL_CA_LOCATION=/etc/ssl/kafka/ca.crt
```

> **STATUS: wired.** Every Kafka client in the platform reads the variables
> above — all 17 of them, across 8 services, which is rather more than the
> "five call sites" an earlier note estimated:
>
> * **Go** (`messaging-svc`, `ws-gateway`, `notification-svc`) via the shared
>   `services/shared/kafkaauth` module, which builds a `Dialer` for every
>   `kafka.NewReader` and a `Transport` for every `kafka.Writer`.
> * **Python** (`auth-svc`, `task-svc`, `integrations-svc`, `telemetry-svc`,
>   `email-worker`) via the shared `services/shared/kafka_security` package,
>   whose `kafka_security_kwargs()` is splatted into every
>   `AIOKafkaProducer` / `AIOKafkaConsumer`.
>
> Leaving `KAFKA_SECURITY_PROTOCOL` unset keeps everything on PLAINTEXT, so the
> bundled broker is unaffected. Setting it to a SASL value **without**
> credentials is a startup error rather than a silent fallback — a client that
> quietly reverted to plaintext would be a deployment that believes it is
> authenticated and is not. Each service logs its resolved protocol at boot.
>
> `KAFKA_SASL_MECHANISM` accepts `PLAIN`, `SCRAM-SHA-256` and `SCRAM-SHA-512`
> and defaults to `PLAIN`. **MSK IAM auth is not supported** — it needs a
> separate signer and the AWS credential chain; use SCRAM-SHA-512 on MSK.
> `KAFKA_SSL_CA_LOCATION` is only needed for a private CA; the system roots are
> used when it is unset.
>
> Until you actually move off it, keep the bundled broker on the **private
> compose network only** (it is never published off-host).

---

## 6. Redis — auth + TLS

The prod `redis` service ALWAYS runs with `--requirepass ${REDIS_PASSWORD}` (no
anonymous access on the shared network). `ws-gateway` and `email-worker` read
`REDIS_URL`; set the password in it.

**TLS (`rediss://`).** Prefer encrypting Redis traffic in prod. The honest
constraint: `ws-gateway` connects via go-redis `redis.ParseURL`, whose
`rediss://` path validates the server cert against the **system root CA store**
and does **not** load a private CA from the URL. So:

- **Managed Redis** (ElastiCache / Upstash / Redis Cloud) with a publicly-trusted
  cert → `rediss://:<pw>@host:6379/0` **just works** (verifying TLS). ✅ Recommended.
- **Self-signed Redis CA** → will NOT verify in `ws-gateway` without a code
  follow-up (inject `TLSConfig.RootCAs`). The compose ships a commented TLS recipe
  (`--tls-port` + certs from `scripts/gen-db-certs.sh REDIS=1`) for that path.
- **No TLS** → keep `redis://:<pw>@redis:6379/0` over the **private** bridge only.

`email-worker`'s redis client similarly honours `rediss://`; the same CA caveat
applies. The default `.env.prod.example` ships `rediss://` (assuming a managed,
publicly-trusted Redis) with the `redis://` fallback commented.

---

## 7. Host hardening: SSH + firewall

Apply the firewall first, then harden SSH. Keep one active session open while
testing so you can recover if a rule is wrong.

### Firewall baseline

```bash
# [WRITE] — changes host firewall state
sudo ufw allow 22/tcp
sudo ufw allow 80/tcp
sudo ufw allow 443/tcp
sudo ufw default deny incoming
sudo ufw default allow outgoing
sudo ufw enable
sudo ufw status verbose
```

That leaves **22, 80, 443 (+ 3478 and 30000-49999/udp for coturn — the `--min-port`/`--max-port` range in `docker-compose.prod.yml`, mirrored by `infra/host/harden-host.sh` — and 50000-50200/udp
plus 7881/tcp for the LiveKit SFU)** reachable — plus **5432**, which is
host-published for DB admin access and gated separately; see below.

`infra/host/harden-host.sh` installs all of these. The two media ranges are not
optional if you run calls, and they fail in a way that does not look like a
firewall problem: with the UDP range closed, a call **connects, shows every
participant, and carries no audio or video**. The TCP port is the fallback for
clients on networks that block UDP outright.

LiveKit's signaling port (7880) is **not opened publicly** — its intended
public door is the TLS-terminated `/livekit` route through Caddy. It IS opened
to the `taskboard` compose bridge subnet only, because Caddy reaches
host-networked LiveKit as a plain host-to-host connection (not a published
Docker port), which ufw's default-deny would otherwise drop. LiveKit's and
coturn's Prometheus metrics ports (7882, 9641) are scoped the same way, for the
`prometheus` container. All three use `harden-host.sh`'s
`TASKBOARD_BRIDGE_SUBNET` variable, which must match the `taskboard` network's
actual subnet (`docker network inspect task-board-prod_taskboard`) — that
subnet is not currently pinned in `docker-compose.prod.yml`, so it can change
across a network recreation, and the variable must be re-checked (and the live
ufw rules reconciled) if it ever does.

### Direct Postgres access (5432)

`docker-compose.prod.yml` publishes postgres as `0.0.0.0:5432:5432` so you can
attach `psql` or a GUI client (DBeaver / pgAdmin / TablePlus) without shelling
into the container.

> **ufw does not protect this port.** Docker's DNAT and FORWARD rules are
> evaluated *before* ufw's chains, so `default deny incoming` has no effect on a
> published port. The gate is a source-IP allowlist in the `DOCKER-USER` chain —
> the one hook that runs ahead of Docker's own ACCEPT.

Install it **before** the container is created, and re-run it whenever your ISP
rotates your address:

```bash
# [WRITE] — edits /etc/ufw/after.rules
sudo bash infra/host/db-allowlist.sh                    # current default allowlist
sudo bash infra/host/db-allowlist.sh 203.0.113.7/32     # after an IP change
```

The script persists its rules in `/etc/ufw/after.rules`, so they survive
`ufw reload` and reboot. Verify from an address that is *not* on the allowlist —
it must time out, not connect and not refuse:

```bash
nc -vz -w 5 <host> 5432     # expected: timeout;  nmap -Pn -p 5432 → filtered
```

#### Connecting from the VPS itself

The allowlist does not apply here (host-local traffic never crosses `FORWARD`),
and `verify-full` works because the server cert's SAN covers `IP:127.0.0.1`:

```bash
psql "postgresql://taskboard@127.0.0.1:5432/postgres?sslmode=verify-full&sslrootcert=infra/postgres/certs/ca.crt"
```

#### Connecting from a workstation

Copy the CA down once, then use `verify-ca`:

```bash
scp <host>:BlissWork/Bliss-Work/infra/postgres/certs/ca.crt ~/blisswork-db-ca.crt
psql "postgresql://taskboard@<host>:5432/postgres?sslmode=verify-ca&sslrootcert=$HOME/blisswork-db-ca.crt"
```

In a GUI client: SSL mode `verify-ca`, root certificate `~/blisswork-db-ca.crt`.

`verify-full` **fails** from a workstation — the leaf cert's SAN is
`DNS:postgres, DNS:localhost, IP:127.0.0.1` and does not include the host's
public address. `verify-ca` still validates the chain against your private CA and
only skips the hostname check. To get `verify-full` off-box you would have to
re-issue the leaf with the public IP/domain in its SAN (the CA, and therefore
every service's `sslrootcert`, can stay as-is).

#### Which role to connect as

Credentials live in `.env.prod` (gitignored). `POSTGRES_USER` / `POSTGRES_PASSWORD`
is the **superuser**: it reaches every database, and it **bypasses Row-Level
Security**. Use it for schema inspection and ops, but never to sanity-check
per-org isolation — RLS will appear to be off. For that, connect as the
per-service role that the app actually uses (`auth_user` → `authdb`,
`task_user` → `taskdb`, …, created in `infra/postgres/init/02-create-roles.sh`)
with the matching `*_DB_PASSWORD`.

### SSH daemon checklist

Recommended `sshd_config` values for a key-based Ubuntu admin user:

```text
PermitRootLogin prohibit-password
PasswordAuthentication no
KbdInteractiveAuthentication no
PubkeyAuthentication yes
X11Forwarding no
MaxAuthTries 3
LoginGraceTime 20
ClientAliveInterval 300
ClientAliveCountMax 2
AllowUsers ubuntu
```

Rollout order:

1. Confirm you can log in as `ubuntu` with your SSH key in a second terminal.
2. Place the config in `/etc/ssh/sshd_config.d/99-hardening.conf`.
3. Run `sudo sshd -t` before restarting SSH.
4. Restart with `sudo systemctl restart ssh`.
5. Open a new SSH session and confirm it works before closing the old one.

If you use a non-default SSH port or a different admin user, update both the
firewall rule and `AllowUsers` before disabling password auth.

---

## 8. WAF (OWASP Core Rule Set) at the edge

The prod Caddy edge enforces a **Coraza** (ModSecurity-compatible) WAF running
the **OWASP Core Rule Set** — SQLi / XSS / RCE / LFI / protocol-anomaly detection
in front of every upstream.

### Custom Caddy build

Stock Caddy has no WAF, so the prod `caddy` service **builds a custom image**
(`infra/caddy/Dockerfile`): `xcaddy build --with
github.com/corazawaf/coraza-caddy/v2`. That module also **embeds the OWASP CRS**
(loaded via the `load_owasp_crs` directive). The WAF Caddyfile is
`infra/caddy/Caddyfile.waf`; the tuning files are mounted from
`infra/caddy/coraza/`:

- `coraza.conf` — engine config. **Currently `SecRuleEngine On` (blocking).** It
  originally shipped `DetectionOnly` so false positives could be watched against
  real traffic first; that is no longer the case, so a CRS false positive now
  returns 403 to real users. Check `SecRuleEngine` in the file itself rather than
  trusting this paragraph.
- `crs-setup.conf` — CRS knobs (anomaly threshold, paranoia level 1, allowed
  methods/content-types for a JSON API + SPA). **This file must stay in the
  `Include` list in `Caddyfile.waf`, after `@crs-setup.conf.example` and before
  `@owasp_crs/*.conf`.** It was silently absent until 2026-07-27, which left
  `tx.allowed_methods` at the CRS default of `GET HEAD POST OPTIONS` — every
  DELETE, PUT and PATCH was 403'd at the edge by rule 911100 and never reached a
  service. That reads like an application permissions bug, not a WAF one; if a
  write endpoint 403s, check `docker compose logs caddy | grep 911100` first.
- `rules/99-tuning.conf` — site-specific exceptions (e.g. skip the WAF for the
  static JWKS document and WebSocket upgrades). Local rule IDs use the
  1,000,000+ range so a CRS upgrade never clobbers them.

### Go-live procedure

1. Deploy with `SecRuleEngine DetectionOnly`. (Verified 2026-11-26: the shipped `infra/caddy/coraza/coraza.conf` now sets `SecRuleEngine On`, so this is not the default — switch it to `DetectionOnly` deliberately for this step. The prod compose file currently mounts `infra/caddy/Caddyfile.internal`, not `Caddyfile.waf`.) Drive real traffic.
2. Watch `docker compose -f docker-compose.prod.yml logs caddy` for CRS hits
   (audit log → stderr). Add exceptions to `rules/99-tuning.conf` for any false
   positives (prefer per-path/per-param `ctl:ruleRemoveTargetById` over a blanket
   `SecRuleRemoveById`).
3. Once clean, set `SecRuleEngine On` in `coraza.conf` and redeploy → the WAF now
   **blocks**. Optionally raise `tx.blocking_paranoia_level` to 2 for deeper
   coverage (re-tune).

### Managed-WAF alternative (recommended at scale)

Put **Cloudflare WAF**, **AWS WAF** (on the ALB/CloudFront in front of the host),
or **Azure Front Door** ahead of the edge and enable their managed OWASP ruleset.
Then you can run the plain edge: swap the `caddy` service to
`image: caddy:2.8-alpine` + the stock `infra/caddy/Caddyfile` (drop `build:` and
the `Caddyfile.waf`/`coraza` mounts). The baseline Coraza ruleset shipped here
remains a portable, self-hosted fallback that needs no third party.

---

## 9. Mail

### Outbound

messaging-svc queues one `mail.outbound` event per external addressee and
`email-worker` relays it, using the same `SMTP_*` credentials as the invite and
notification mail. No extra configuration is needed for it to send.

Task-assignment notices use the same `email-worker` relay and SMTP
configuration. The task row and `task.assigned` event are committed together
by task-svc; the worker sends only to the current active member's verified
address, and follows the existing offline-notification gate. Each recipient
gets a separate message, so channel members never see one another's addresses.
Transient recipient-directory failures are retried through the existing Kafka
retry/DLQ path; resolving the allocator for attribution is best-effort and
cannot suppress the recipient's message. The worker deduplicates by event and
recipient in its own database. SMTP and that database cannot participate in
one transaction, however: if SMTP accepts a message and the worker stops
before recording it as sent, a Kafka retry can deliver a duplicate.
Exactly-once external delivery is not guaranteed.

These system-generated notices are not member-composed mail and therefore do
not create `mail_messages` rows or appear in the Sent folder; that history is
owned by messaging-svc and covers mail authored through its compose flow.

**Attachments** ride as MIME parts. The bytes are NOT on the Kafka event — the
broker's default message cap is 1 MB and a mail to five external addresses would
carry five copies of every file — so the event names them and email-worker
fetches each one from `GET /internal/mail/{mailId}/attachments/{id}` on
messaging-svc, which is the service the `media_blobs` volume is mounted into.
That endpoint takes messaging-svc's own `MESSAGING_INTERNAL_TOKEN` and, like every other
`/internal/` path, is 404'd at the edge — it must stay unreachable from outside.

`MAIL_ATTACHMENT_BUDGET_BYTES` (default 10 MiB) caps the RAW bytes carried on one
email. Base64 adds about a third, so the default lands near 13.6 MB on the wire,
under the 25 MB Gmail accepts and the 20 MB or less common elsewhere. Uploads
themselves are capped by `MEDIA_MAX_BYTES` (100 MB), so a file can legitimately
be far too large to email: those are NAMED in the message rather than dropped
silently, and the in-app copy still carries every one. Raise the budget only as
far as your provider and your recipients' will accept — a message over the limit
is rejected at the far end, not truncated.

#### Sending a member's mail

Every mail a member composes, and every mail the product itself sends (invites,
password resets, notifications), goes out over the SMTP relay. Getting relayed
mail *accepted* is a DNS question, because it goes out under the member's
identity while being authenticated by yours:

| | invite / reset / notification mail | mail a member composed |
|---|---|---|
| `From:` header | `SMTP_FROM` | the member's name and account address |
| SMTP envelope sender | `SMTP_FROM` | `SMTP_FROM` |

The envelope is what your relay authorises and what **SPF** is checked against,
so it stays on `SMTP_FROM` in both cases and both pass SPF.

**DMARC is the part that needs a decision.** DMARC asks whether the `From:`
DOMAIN authorised this deployment, and it is satisfied by either SPF or DKIM
being *aligned* with that domain. For member mail the From domain is the
member's, not `SMTP_FROM`'s, so:

- **Members on a domain you control** (the usual case — everyone is
  `@yourcompany.com`): publish the SPF include and the DKIM key your provider
  gives you on that domain, and member mail is fully aligned. Nothing else to do.
- **Members on domains you do not control**: their mail is unaligned. A domain
  publishing `p=none` still delivers; `p=quarantine` or `p=reject` will not.
  Either have those domains authorise your provider, or accept that mail from
  them lands in spam.

Check what a domain currently publishes before assuming, e.g.
`dig +short TXT _dmarc.example.com`.

A relay on a domain you do NOT control — a personal Gmail account, say — is the
worst case and worth naming explicitly: nothing authenticates the member's
domain, so every mail arrives as an unfamiliar third party asserting one of your
people's identity, which is what spam filtering exists to catch. Connect the
mailboxes, or move the relay onto a provider you can align with the member
domain. `SMTP_FROM` on a free-mail provider is a temporary measure, not a
configuration.

#### Which way did a given mail actually go?

`email-worker` records the answer per mail in `emaildb.mail_transport`
(`provider` or `relay`) and logs `relay_mail_sent_via_provider` or
`relay_mail_sent`. The record is also what makes the two consistent: a mail with
several external recipients arrives as one event per address, and the copies
after the first read this rather than deciding again.

### The directory projection every mail path depends on

Both directions resolve an address to a person through
`messagingdb.user_projection.email`, which auth-svc fills by putting the address
on the `user.created` event. Two things break at once when a row's email is
missing, and neither announces itself:

- **A colleague reads as an outsider.** Mail addressed to a member does not
  resolve, so it is not delivered into their BlissWork Inbox and is relayed out
  over SMTP instead. It arrives in their real mailbox and nowhere else, which
  looks like the inbox being broken rather than like a directory gap.
- **Mail leaves under the wrong `From:`.** The header is stamped from the same
  column, and an empty one falls back to `SMTP_FROM` — so a member's mail
  arrives from the deployment's relay address.

Members who joined before their auth-svc release carried the address on the
event have no value. Re-emit the directory for an org to fill them in:

```
# [WRITE] — re-emits user.created for every active member of the org
curl -fsS -X POST -H "X-Internal-Token: $AUTH_INTERNAL_TOKEN" \
  http://auth-svc:8001/internal/users/reproject/<orgId>
```

It re-emits `user.created` for every active member, so the ordinary consumer
path fills every projection at once. Idempotent — each emission carries a fresh
event id and drives an upsert of values auth-svc is already authoritative for.
Verify with `SELECT count(*) FILTER (WHERE email IS NULL) FROM user_projection;`
against `messagingdb`.

### Inbound

There are two ways mail gets INTO a BlissWork inbox, and a deployment can use
either, both, or neither. A deployment does not terminate SMTP itself.

#### Terminating SMTP yourself (whole domain, no per-user OAuth)

Point a domain's MX at whatever parses mail for you and have it POST the parsed
result to the ingestion endpoint below. This is what to use when BlissWork should
be the real mailbox for an address rather than a copy of one.

```
POST http://messaging-svc:8004/internal/mail/inbound
X-Internal-Token: $MESSAGING_INTERNAL_TOKEN
Content-Type: application/json

{ "orgId": "<uuid>", "externalMessageId": "<RFC 5322 Message-ID>",
  "fromAddress": "sender@outside.example", "fromName": "Sender Name",
  "subject": "...", "bodyText": "...", "bodyHtml": "",
  "to": ["colleague@yourdomain"], "cc": [], "sentAt": "2026-08-18T09:00:00Z" }
```

Notes for whoever wires this up:

- **The contract is parsed mail, not raw MIME.** MIME parsing belongs in the
  component that already has to do it (your provider's webhook, an LMTP shim, a
  fetch job), and keeping it out of messaging-svc means the service never parses
  a byte stream from the internet.
- **Auth is messaging-svc's own `MESSAGING_INTERNAL_TOKEN`** (per-service secrets
  replaced the single shared token; see `KEY-ROTATION.md`). The route sits outside `/api/v1`, so it
  has no JWT middleware and no CORS, and it must NOT be published through Caddy.
  It is reachable only from inside the deployment network.
- **`externalMessageId` is the dedup key** and is required. Webhooks retry, and
  a mail delivered twice is worse than one delivered late. A repeat answers
  `200 {"duplicate": true}` — deliberately not an error, because a retrying
  sender treats anything but success as "try again".
- **Addresses that do not resolve to an active member of `orgId` are dropped.**
  If none resolve, the request is rejected (422) rather than storing a mail
  nobody can ever see. This endpoint delivers into BlissWork mailboxes; it does
  not relay onward.

---

## 10. Quick checks

```bash
# Validate the prod compose before deploying (use the example env to satisfy
# interpolation if .env.prod isn't on this box yet).
docker compose -f docker-compose.prod.yml --env-file .env.prod.example config -q

# [WRITE] Generate dev/staging DB TLS certs (and verify the chain).
scripts/gen-db-certs.sh
openssl verify -CAfile infra/postgres/certs/ca.crt infra/postgres/certs/server.crt

# Confirm Postgres is actually serving TLS (inside the compose network):
#   psql "postgresql://auth_user:***@postgres:5432/authdb?sslmode=verify-full&sslrootcert=/etc/ssl/db/ca.crt" -c '\conninfo'
# → should report "SSL connection (protocol: TLSv1.3, …)".

# Confirm the WAF is compiled into the edge image ([WRITE]: builds an image — do not build on the prod host):
docker compose -f docker-compose.prod.yml build caddy
docker compose -f docker-compose.prod.yml run --rm --no-deps caddy caddy list-modules | grep coraza

# Readiness of each HTTP service (through Caddy or on the internal network).
for p in 8001 8002 8003 8004 8080; do curl -fsS localhost:$p/readyz && echo " $p OK"; done

# Confirm the fleet is actually multi-replica, and that the edge can see every
# member (the second command must list one IP per running container).
docker compose -f docker-compose.prod.yml ps --format '{{.Service}}\t{{.Name}}\t{{.Status}}'
docker compose -f docker-compose.prod.yml exec caddy nslookup task-svc

# JWKS sanity (should list the active kid, and during rotation both kids).
curl -fsS https://$DOMAIN/.well-known/jwks.json | jq '.keys[].kid'
```

---

## 11. Call recording (merged from RECORDING.md)

Recording is **off** by default (`RECORDINGS_ENABLED=false` in `.env.prod.example`; checked 2026-12-04). This section
is what it does when on, what it costs to turn on, and what you owe the people in the room. Status of the feature:
Implemented per source; whether it has ever been enabled in production is **Unknown** here (the generated
`infra/livekit/livekit.recording.yaml` is absent from the tree, consistent with it being off).

### 11.1 What it records, and what it never records

| Call kind | Recorded |
| --- | --- |
| Meeting (`/meetings`) | yes |
| Channel call | yes |
| 1:1 call in a chat | **never** |

A one-to-one call is the closest thing this product has to a phone call between two people, and a deployment-wide
switch is the wrong place to decide that those are taped. The rule lives in `api.startRecording` in messaging-svc, not
in configuration, so it cannot be turned off by an environment variable. (Code check: `startRecording` /
`startRecordingAndReflect` exist in `services/messaging-svc/internal/api/calls.go`; the 1:1 exclusion itself was not
re-read.)

Everyone in a recorded call is told, on the call itself: `CallDTO` carries `recordingStatus: "RECORDING"` while it
runs, and the Meetings card says *"This call is being recorded"*. In two-party-consent jurisdictions that notice is a
legal requirement rather than a courtesy — check what your own users are owed before enabling this, and remember that
a meeting link can be redeemed by someone in another organisation entirely.

Recordings are one MP4 per call, stored beside chat attachments — same volume or bucket, same per-org prefix — so
deleting an organisation (`blob.Store.RemoveOrg`) takes its recordings with it. Nothing expires them automatically:
that is a retention policy you have to add.

### 11.2 Why it is not just a flag

Recording is done by **LiveKit Egress**, a separate process that joins the room as a hidden participant, composites it
and writes the file. It takes its work from the SFU **over Redis**.

This deployment's SFU deliberately has no Redis. It runs with host networking (it needs a 200-port contiguous UDP
range), so it cannot resolve `redis` on the compose bridge, and `infra/livekit/livekit.yaml` says so at length.
Enabling recording is therefore a topology change:

```
livekit-server (host net) ──┐
                            ├── Redis ── livekit-egress (bridge) ── media volume / bucket
messaging-svc (bridge) ─────┘                    │
        ▲                                        │
        └──────── webhook: egress_ended ─────────┘
```

### 11.3 Turning it on

All steps below are [WRITE] (they change deployment state). Do not run them on production without the owner's go-ahead.

1. **Storage.** Nothing to do on `MEDIA_BACKEND=s3` — egress uploads to the same bucket and prefix. On `fs`, egress
   writes into the `media_blobs` volume, and `RECORDINGS_EGRESS_ROOT` must be the path **the egress container** has it
   mounted at (the `livekit-egress` service in `docker-compose.prod.yml` uses `/var/lib/blisswork/media`, the same as `MEDIA_ROOT`).

2. **Render the recording LiveKit config** — set `LIVEKIT_CONFIG_FILE=./infra/livekit/livekit.recording.yaml` in `.env.prod`
   so the `livekit` service mounts the generated, git-ignored copy (`.gitignore` has the entry), not the tracked `livekit.yaml`; do not paste the
   Redis password into a tracked file. Run
   `set -a; . ./.env; . ./.env.prod; set +a; bash scripts/render-livekit-recording-config.sh` (see the header of that
   script; it appends the Redis block to a gitignored copy). The `webhook:` block is already unconditional in the
   tracked `infra/livekit/livekit.yaml` (its `api_key` comes from `LIVEKIT_WEBHOOK_API_KEY`), so recording is not what
   enables room-lifecycle callbacks. The webhook URL it uses is `https://<host>/api/messaging/livekit/webhook` —
   **not** `/livekit/webhook`, which the edge proxies to the SFU itself, so the callback would arrive back at LiveKit
   and the recording would sit in `RECORDING` for ever. (As checked 2026-12-04 the tracked file hard-codes the host
   `app.blissworknetwork.com` in that URL; `webhook.urls` is a list with no environment equivalent, so edit it for any
   other host.) **Warning:** this file is a single-file bind mount: `docker compose restart livekit` is not enough, the
   container must be **recreated**.

3. **`.env.prod`** — `RECORDINGS_ENABLED=true` (plus `RECORDINGS_EGRESS_ROOT` on `fs`). messaging-svc refuses to boot
   if recording is on and it has nowhere to write, which is deliberate: a recording that silently goes nowhere is worse
   than one that never starts.

4. **Publish Redis on loopback, then bring it up with the `recording` profile**, and with BOTH env files.
   Recording is the `recording` profile of `docker-compose.prod.yml` (it used to be the overlay
   `docker-compose.recording.yml`). The Redis publish is the one part a profile cannot express — it changes the
   RUNNING `redis` container — so it is a commented block on the `redis` service: uncomment

   ```
       ports:
         - "127.0.0.1:6379:6379"
   ```

   (loopback only, because a published Docker port bypasses ufw — §7), then:

   ```
   docker compose --env-file .env --env-file .env.prod --profile recording \
     -f docker-compose.prod.yml up -d \
     redis livekit-egress messaging-svc
   ```

   Recreating `redis` is a brief outage for every service that uses it (presence, replay outbox, RTC signalling):
   do it in a maintenance window.

5. **Recreate the SFU** so it picks up the new config: `docker compose ... up -d --force-recreate livekit`.

### 11.4 Checking it works

```
docker compose logs livekit-egress | tail        # "starting egress service"
docker compose logs messaging-svc | grep -i record
```

Start a meeting, then:

```sql
SELECT call_id, status, size_bytes, duration_ms, error
FROM call_recordings ORDER BY started_at DESC LIMIT 5;
```

* `RECORDING` and staying that way after the call ended → the webhook is not arriving. Check the URL in `livekit.yaml`
  first (see the trap above), then whether the WAF ate it — the callback goes through Coraza (§8) like any other small
  JSON POST, and a 403 in the Caddy log is the tell. The route is deliberately outside `/api/v1` and outside the JWT
  middleware; the signature over the body is what authenticates it, and messaging-svc logs `livekit webhook rejected`
  when that check fails.
* `FAILED` with an error → read `error`. `disk full`, a missing `SYS_ADMIN` capability (Chrome cannot start) and a wrong
  bucket all land here.
* `READY` but playback 404s → the key and the storage disagree. On `fs` that is almost always `RECORDINGS_EGRESS_ROOT`
  pointing somewhere egress does not actually have the volume; on `s3`, a `MEDIA_S3_PREFIX` mismatch.

### 11.5 Turning it off

[WRITE] Set `RECORDINGS_ENABLED=false`, recreate messaging-svc, drop the `recording` profile, unset `LIVEKIT_CONFIG_FILE` and re-comment the Redis `ports:` block. Existing recordings stay playable
— playback reads the blob store directly and needs no egress. Re-comment the `redis:` block in `livekit.yaml` if you
also stop publishing Redis, or livekit-server will fail at startup looking for it. (As of the 2026-12-04 tree, the
Redis block is appended only to the generated `livekit.recording.yaml`, per `scripts/render-livekit-recording-config.sh`
and the `livekit-egress` service in `docker-compose.prod.yml`; the tracked `livekit.yaml` carries it only as comments — so the re-comment step
applies to anyone who pasted it into the tracked file by hand, which the script header says the old runbook asked for.)

### 11.6 Cost

Room composite runs a headless browser plus an encoder per recording — the most CPU-hungry thing in the stack per unit
of work, on the same host as the SFU. The `livekit-egress` service sets no CPU ceiling (the VM is the boundary), so concurrency is
limited by what the host can sustain — recordings slow down or queue beyond that; size the host before turning this on
somewhere busy.

---

## Known limitations and stale items flagged (checked 2026-12-04)

- **Citation check.** Code and compose comments cite this file: `docs/OPERATIONS.md §6` (compose Kafka comments at
  `docker-compose.prod.yml` ~735/750/787) — but the Kafka recipe is §5 and Redis is §6; `§7` for Redis TLS
  (`docker-compose.prod.yml` ~632, `scripts/gen-db-certs.sh` ~116) — Redis TLS is §6, while §7 is host hardening (the
  `db-allowlist.sh` §7 citation is correct); `§9` for mail (`services/email-worker/app/mailer.py`,
  `infra/caddy/Caddyfile.waf`) is correct; §4 (key rotation) is cited by name only. These are stale numbers **in the
  code comments**, not renumbering requests; they are left for the code owners to fix.
- **Stale compose comment.** `docker-compose.prod.yml` (~745) still says the in-tree Kafka clients read only
  `KAFKA_BROKERS` and do not wire SASL/TLS. §5 above ("STATUS: wired") matches the tree (shared `kafka_security` /
  `kafkaauth` packages exist and are used across Python and Go services); the compose comment is out of date.
- **Recording runbook cited by code.** `services/messaging-svc/internal/api/errors.go` (~212),
  `scripts/render-livekit-recording-config.sh` (header) and `docker-compose.prod.yml` (~102) cite `docs/RECORDING.md`
  by name; that content is now §11 here, so those citations still name the removed `RECORDING.md` and need repointing when the citing files are next edited.
- `NOTIFICATION_PARTITIONS` is still not passed by the prod `kafka-init` service (§5): configuration gap, unchanged.
- `SecRuleEngine` is `On` in `infra/caddy/coraza/coraza.conf` and the prod compose mounts `infra/caddy/Caddyfile.internal`,
  not `Caddyfile.waf` (§8), both re-confirmed 2026-12-04.
- §1 lists the base env for the original six services; additional services (integrations, telemetry, sticky, billing,
  delivery, doc-converter, LiveKit/coturn) have their own variables documented in `.env.prod.example` and the
  deployment docs.

## Related documentation

[`DEPLOY.md`](./DEPLOY.md), [`KEY-ROTATION.md`](./KEY-ROTATION.md), [`SECURITY.md`](./SECURITY.md),
[`BACKUPS.md`](./BACKUPS.md), [`operations/DEPLOYMENT_AND_INFRASTRUCTURE.md`](./operations/DEPLOYMENT_AND_INFRASTRUCTURE.md),
[`../INFRASTRUCTURE.md`](../INFRASTRUCTURE.md) (Helm/PgBouncer path). Merged from RECORDING.md.

## Last verified

**Header and inventory re-check 2026-12-30** against the tree (compose ports/profiles, `.env.prod.example`, absence of a Helm chart); section bodies were not re-verified on that date.

2026-12-04 — consolidated from 2 source documents (OPERATIONS, RECORDING); not re-verified against a live system.
Cheap tree checks done on 2026-12-04: referenced scripts/compose files exist; env var names occur in the tree; `jwks()`
previous-key support, `02-create-roles.sh` role list, `coraza.conf` `SecRuleEngine On`, Caddyfile.internal mount, the
webhook URL in `livekit.yaml` and the `RECORDINGS_ENABLED=false` default were read. Corrections applied to §2, §3, §4
(marked inline).
