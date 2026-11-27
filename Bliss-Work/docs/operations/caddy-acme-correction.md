# Caddy ACME correction — proposal (not applied)

The running config is `infra/caddy/Caddyfile.internal` (bind-mounted as `/etc/caddy/Caddyfile`), **unchanged and equal to git HEAD**.
The proposal is `infra/caddy/Caddyfile.internal.proposed`. Caddy was **not restarted or reloaded**.

## Findings
1. **TLS for every public name is terminated upstream, so Caddy never needs a certificate of its own.**
   - `app.blissworknetwork.com` -> shared nginx-proxy `192.168.30.2` (holds the certificate) -> Caddy plain `http://:8088`.
   - `communication.rnrtechs.com` -> served at `51.68.220.117` with a valid Let's Encrypt certificate (expires 2027-02-04), response header `Via: 1.1 Caddy` (apparently a different Caddy on another host; not verifiable from here).
   - `blissworknetwork.com` -> the shared nginx edge, valid certificate (expires 2027-02-10).
2. **This Caddy has never obtained a certificate.** Its `/data` volume holds only ACME *account* keys and challenge tokens (since 2026-10-27), no certificate.
3. **Every start it tries and fails**, for `communication.rnrtechs.com` and `blissworknetwork.com` (the two sites that still carry ACME subjects):
   - `tls-alpn-01`: `tls: internal error` (the validator reaches 51.68.220.117) / `tls: no application protocol` (reaches 183.82.156.92, the nginx edge, which does not speak `acme-tls/1`).
   - `http-01`: `Error reading HTTP response body: reader size limit exceeded` (the validator gets a full web page, not the challenge token).
   - Each attempt is a failed Let's Encrypt validation; repeated restarts risk the failed-validation rate limit (5/hour per hostname per account).
4. **Not a storage or permissions problem**: `caddy_data` is a persistent named volume, root-owned 0700, writable, account keys retained across recreates.
5. **No inbound connection to `:443`/`:80`/`:8088`** was observed in a 30 s sample (low traffic; supportive, not proof). The structural point (finding 2) is the real evidence: `:443` TLS here has never worked.
6. **The ACME account email is a placeholder** (`your-email@rnrtechs.com`, from `ACME_EMAIL` in `.env.prod`), so Let's Encrypt expiry/problem notices go nowhere. Moot if ACME is turned off; wrong if it is ever turned on.
7. Other hostnames appear in historical challenge tokens (`app.blissworknetwork.com`, `blisswork.rnrtechs.com`): leftovers, not in the config.

## The proposed change
Global options only (`infra/caddy/Caddyfile.internal.proposed`): replace `email {$ACME_EMAIL}` with `auto_https disable_certs` and a comment recording the evidence.
`disable_certs` turns off certificate management only; it does **not** touch site blocks, routes, the `:80 -> https` redirect or `trusted_proxies`.

Validated with the exact running image (`task-board/caddy-waf:3d28c0ce`, Caddy v2.11.4) in throwaway `--network none` containers:
- `caddy validate`: **Valid configuration** for both files.
- Adapted-JSON delta current -> proposed is exactly: `servers/srv0/automatic_https = {disable_certificates: true}`, `servers/srv1/automatic_https = {disable_certificates: true}`, and removal of the `apps/tls` ACME automation block. **No route, matcher or header differs.**
- On the wire nothing changes: `:443` has no certificate today either. The failed Let's Encrypt validations stop.

## If ACME is needed after all
Only if some deployment makes this Caddy terminate TLS for a public name itself. Then keep ACME for **those names only**, set a real
`ACME_EMAIL` (a monitored mailbox) in `.env.prod`, and make sure port 80/443 validation traffic actually reaches this Caddy (it currently reaches the upstream hosts).

## How to apply when approved (zero-downtime, no restart)
The Caddyfile is a **single-file bind mount**: replacing the file with `cp`/`sed -i` creates a new inode and the container keeps reading the old one. Write *into* the existing file, then reload:
```bash
cd infra/caddy
cp -p Caddyfile.internal /home/blisswork/backups/Caddyfile.internal.before-acme-off      # rollback copy
cat Caddyfile.internal.proposed > Caddyfile.internal                                      # same inode
docker exec task-board-prod-caddy-1 caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile
docker exec task-board-prod-caddy-1 caddy reload   --config /etc/caddy/Caddyfile --adapter caddyfile
docker logs --since 1m task-board-prod-caddy-1 | grep -c acme        # expect: no new ACME activity
```
Verify afterwards: `curl -s http://127.0.0.1:2019/config/apps/http/servers/srv1/automatic_https` shows `disable_certificates:true`; app traffic via `192.168.30.2` still returns 200; `edge-probe.sh` unchanged.
**Rollback:** `cat <backup> > Caddyfile.internal` and `caddy reload` again.
A reload keeps connections; the only visible effect is the absence of new ACME attempts. (The Makefile deploy path may overwrite the file from git; commit the change if it should persist.)
