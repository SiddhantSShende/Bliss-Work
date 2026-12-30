# BLISSWORK — AXEBOM PHASE 11: `apps/web/Dockerfile` END-TO-END VERIFICATION

**Prepared:** 2026-12-29. Closes the one item Phase 10 left open: the `apps/web/Dockerfile` non-root (`USER nginx`) change was "FIX IMPLEMENTED, UNVERIFIED" because the full-context build was blocked by the harness's auto-mode classifier in Phase 10. This session ran it directly in the foreground and it was not blocked.

## What was found

The full build (`docker build -f apps/web/Dockerfile --build-arg VITE_BUILD_SHA=test .`) succeeded on the first attempt — no classifier block this time. But running the built image standalone (`docker run`) **failed to start**:

```
2026/12/29 04:42:54 [emerg] 1#1: mkdir() "/var/cache/nginx/client_temp" failed (13: Permission denied)
nginx: [emerg] mkdir() "/var/cache/nginx/client_temp" failed (13: Permission denied)
```

Root cause: the official `nginx:1.27-alpine` image only creates `/var/cache/nginx/*_temp` and `/var/run/nginx.pid` at container startup, as root, before nginx's master process drops privilege to the `nginx` worker user per the `user nginx;` directive in `nginx.conf`. Setting `USER nginx` on the whole container (master included) skips that root-owned setup step entirely, so nginx's own attempt to create those paths at startup hit a root-owned, non-writable `/var/cache/nginx` directory and the master process failed to start.

**This means the Phase 10 report's confidence-by-analogy for this item was wrong in its specific conclusion** (it reasoned the pattern was "proven safe" by the other three `USER`-added Dockerfiles, which don't have an equivalent startup-time directory-creation step) — exactly the kind of untested claim this program's rules say not to accept. The ledger is corrected below rather than silently fixed.

## Fix applied

`apps/web/Dockerfile`, runtime stage, before `USER nginx`:

```dockerfile
RUN mkdir -p /var/cache/nginx/client_temp /var/cache/nginx/proxy_temp \
             /var/cache/nginx/fastcgi_temp /var/cache/nginx/uwsgi_temp \
             /var/cache/nginx/scgi_temp \
 && touch /var/run/nginx.pid \
 && chown -R nginx:nginx /var/cache/nginx /var/run/nginx.pid
```

## Verification performed (real commands, this session)

1. Rebuilt the image with the fix (`docker build`, clean exit, SPA bundle built).
2. `docker run -d` standalone, bind-mounting the project's real `infra/nginx/default.conf` (listen 8080) the same way `docker-compose.prod.yml` does — not the stock image default.
3. Container stayed running (`State.Running=true`, `ExitCode=0`), no crash loop.
4. `docker exec ... id` → `uid=101(nginx) gid=101(nginx) groups=101(nginx)` — confirmed non-root.
5. `curl http://127.0.0.1:<mapped-8080>/` → `HTTP 200`, serving the real built SPA `index.html`.
6. `curl .../version.json` → `{"application":"BlissWork","version":"test","commit":"test"}` — confirms the release-identity file (served to clients at `/api/system/version` via Caddy) is correct and readable.
7. Access log lines for both requests appeared in `docker logs`, confirming the worker processes (running as `nginx`, not root) could actually serve traffic, not just bind the socket.
8. All test containers and images removed after verification (`docker rm -f`, `docker rmi`) — nothing left behind on this host, nothing pushed to a registry, nothing touched on the live stack.

## Disposition

| Item | Phase 10 status | Phase 11 status |
|---|---|---|
| `apps/web/Dockerfile` `USER nginx` + non-root cache/pid setup | FIX IMPLEMENTED, UNVERIFIED (blocked); confidence-by-analogy was wrong on inspection | **VERIFIED FIXED** — real build, real run, real HTTP 200, confirmed non-root, using the actual production nginx config via bind mount |

## What this does not change

- Production today still runs nginx via the host-build `web-builder` + bind-mounted `web_dist` volume path, not this image (confirmed unchanged in Phase 7C). This fix makes the pullable-image path correct; it does not cut production over to it. Adopting it still requires the separate, deliberate step described in the Dockerfile's own header comment (point the compose `nginx` service at this image, drop `web-builder`), which is an operator decision, not something this phase did.
- The coordinated `listen 8080` port change (nginx + all 4 Caddyfiles) from Phase 10 is unchanged and was exercised as part of this verification (the bind-mounted `default.conf` is the actual post-change file).
