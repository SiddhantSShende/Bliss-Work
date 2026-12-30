# syntax=docker/dockerfile:1
#
# The web SPA as a pullable image.
#
# WHY THIS EXISTS: production currently builds the bundle with the one-shot
# `web-builder` service in docker-compose.prod.yml — a node container that
# bind-mounts the whole repo and writes into the `web_dist` volume. That works
# only when the build happens ON the production host. A build VM has no repo to
# mount and no volume to write into, so the bundle has to become an artifact
# that can be pushed to a registry and pulled. This is that artifact.
#
# ── BUILD CONTEXT IS THE REPOSITORY ROOT, not apps/web ──────────────────────
# @taskboard/web depends on three sibling workspaces (@taskboard/app,
# @taskboard/shared, @taskboard/ui), and all three export raw ./src/*.ts that
# Vite compiles from source — there is no per-package build step. So the build
# needs the whole workspace:
#
#     docker build -f apps/web/Dockerfile --build-arg VITE_BUILD_SHA=$(git rev-parse --short HEAD) .
#
# .dockerignore at the repo root keeps that context to roughly source size.
#
# ── ADOPTING IT ─────────────────────────────────────────────────────────────
# This file changes nothing on its own. To cut production over, point the nginx
# service at this image instead of the web_dist volume and drop web-builder and
# its `depends_on: service_completed_successfully`. Until then both paths
# coexist and production keeps building the bundle the way it always has.

# ── Build stage ─────────────────────────────────────────────────────────────
# Same node digest the web-builder service already pins, so the bundle produced
# here is byte-comparable with the one production builds today.
FROM node:22-alpine@sha256:0a7108bf6c7bf5de370ffb1a3ed6be93d405b43ff159f681a8d18c0e2bc2e402 AS build

ENV npm_config_update_notifier=false \
    # `npm ci` at the root installs every workspace, and the root devDependencies
    # include electron and playwright. Their postinstall steps would pull ~500 MB
    # of binaries that a Vite build never touches. Skipping them is the whole
    # difference between a two-minute and a ten-minute cold build.
    ELECTRON_SKIP_BINARY_DOWNLOAD=1 \
    PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1

WORKDIR /workspace

# Manifests and the lockfile first, so the install layer is reused for every
# commit that does not change the dependency graph. Every workspace listed in
# the root `workspaces` glob must be present or `npm ci` cannot resolve the tree.
COPY package.json package-lock.json .npmrc ./
COPY packages/app/package.json       packages/app/
COPY packages/shared/package.json    packages/shared/
COPY packages/ui/package.json        packages/ui/
COPY apps/web/package.json           apps/web/
COPY apps/desktop/package.json       apps/desktop/
# @taskboard/graph-gw is a workspace too (it imports @taskboard/shared, which
# is what keeps its schema and the REST contract from drifting). Its manifest
# must be present or `npm ci` cannot resolve the tree — even though the web
# bundle never imports a line of it.
COPY services/graph-gw/package.json  services/graph-gw/
# patches/ is applied by patch-package below (see "Why --ignore-scripts").
COPY patches/                        patches/

# ── Why --ignore-scripts ────────────────────────────────────────────────────
# `npm ci` at the root installs every workspace, and apps/desktop depends on
# get-windows — a native module with no musl prebuild. Its install script tries
# to compile against Windows headers on Alpine, fails, and takes the whole
# install with it, so this image could not build at all.
#
# Skipping lifecycle scripts is safe for a Vite build: esbuild and @swc/core
# both ship their platform binaries as optional dependency PACKAGES rather than
# as a postinstall download, so npm places them without running anything. Not
# executing arbitrary install-time code in a build that produces a public bundle
# is worth having on its own.
#
# That also skips the root `postinstall` (patch-package), so it is run explicitly
# right after. It applies only the committed patches/, offline, and executes no
# package code. patch-package exits 0 outside CI even if a patch fails to apply,
# so a stale patch degrades to an unpatched (identical-output) build.
RUN --mount=type=cache,target=/root/.npm,sharing=locked \
    npm ci --ignore-scripts && npx --no-install patch-package

# Sources last: these change on nearly every commit, so nothing above should
# depend on them.
COPY packages/ packages/
COPY apps/web/ apps/web/

# ── The bundle is DOMAIN-AGNOSTIC ───────────────────────────────────────────
#    apps/web/vite.config.ts refuses to build a production bundle unless the
#    service URLs below are set, but they no longer name a host. A value that
#    starts with "/" is resolved against the origin the page is served from
#    when the app starts (apps/web/src/resolveBase.ts), so ONE image, one
#    digest, serves app.blissworknetwork.com or any
#    other domain whose edge routes /api/*, /ws and /graphql to this stack
#    (infra/caddy/Caddyfile*). Nothing here is a secret: every value ships in a
#    public bundle.
#
#    To point a build at an API on a DIFFERENT host, override a value with an
#    absolute URL (--build-arg VITE_AUTH_BASE=https://api.example.com/auth).
#    Such an image is then specific to that deployment, so don't promote it.
ARG VITE_AUTH_BASE=/api/auth
ARG VITE_TASK_BASE=/api/tasks
ARG VITE_NOTIFICATION_BASE=/api/notifications
ARG VITE_MESSAGING_BASE=/api/messaging
ARG VITE_INTEGRATIONS_BASE=/api/integrations
ARG VITE_TELEMETRY_BASE=/api/telemetry
ARG VITE_STICKY_BASE=/api/sticky
ARG VITE_WS_URL=/ws

# The read-composition GraphQL gateway. EMPTY BY DEFAULT and deliberately so: an
# unset value makes every screen take its REST path, so the gateway is opted
# into per build rather than switched on for everyone the moment it exists.
# The client appends "/graphql" itself, so the value is the bare origin: "/"
# (resolved to this page's origin), NOT "/graphql".
ARG VITE_GRAPH_BASE=

# Stamped into the bundle so Settings → About reports which commit is live.
# Vite only exposes VITE_-prefixed vars to client code. Defaults to "dev" for a
# hand-run build, matching web-builder's behaviour.
ARG VITE_BUILD_SHA=dev

ENV VITE_BUILD_SHA=$VITE_BUILD_SHA \
    VITE_STICKY_BASE=$VITE_STICKY_BASE \
    VITE_AUTH_BASE=$VITE_AUTH_BASE \
    VITE_TASK_BASE=$VITE_TASK_BASE \
    VITE_NOTIFICATION_BASE=$VITE_NOTIFICATION_BASE \
    VITE_MESSAGING_BASE=$VITE_MESSAGING_BASE \
    VITE_INTEGRATIONS_BASE=$VITE_INTEGRATIONS_BASE \
    VITE_TELEMETRY_BASE=$VITE_TELEMETRY_BASE \
    VITE_WS_URL=$VITE_WS_URL \
    VITE_GRAPH_BASE=$VITE_GRAPH_BASE

RUN npm run build -w @taskboard/web

# ── Runtime stage ───────────────────────────────────────────────────────────
# The site config stays a bind-mount (infra/nginx/default.conf) rather than being
# baked in: routing and cache headers are operational settings that should be
# tunable without a rebuild, and that is how the running nginx service is already
# wired.
FROM nginx:1.31-alpine@sha256:df221db836e1754089190208cee7eeda94f233197056426eda74a43ab1abeac2

# Root-owned and read-only to the unprivileged nginx user: nginx only READS the docroot (no --chown).
COPY --from=build /workspace/apps/web/dist /usr/share/nginx/html

# Release identity, served at GET /api/system/version (Caddy rewrites that path
# to /version.json; see infra/caddy/Caddyfile*). It carries no timestamp, so the
# image content depends only on the commit and every host that runs this image
# reports exactly the same document. Built here, in the image, because the image
# is the one artifact guaranteed to be identical on every domain.
ARG VITE_BUILD_SHA=dev
ARG RELEASE_VERSION=
RUN printf '{"application":"BlissWork","version":"%s","commit":"%s"}\n' \
      "${RELEASE_VERSION:-$VITE_BUILD_SHA}" "$VITE_BUILD_SHA" \
      > /usr/share/nginx/html/version.json

# The base image only ever creates these paths at container startup, as root
# (master process starting as root, dropping to the `nginx` worker user per
# the `user nginx;` directive). Running the master itself as `nginx` from the
# start skips that step, so nginx's own mkdir of /var/cache/nginx/*_temp and
# its pid file both hit a root-owned, non-writable directory and nginx fails
# to start (confirmed by actually running the image: "mkdir() \"/var/cache/
# nginx/client_temp\" failed (13: Permission denied)"). Pre-create and chown
# the exact paths nginx itself needs to write at runtime.
RUN mkdir -p /var/cache/nginx/client_temp /var/cache/nginx/proxy_temp \
             /var/cache/nginx/fastcgi_temp /var/cache/nginx/uwsgi_temp \
             /var/cache/nginx/scgi_temp \
 && touch /var/run/nginx.pid \
 && chown -R nginx:nginx /var/cache/nginx /var/run/nginx.pid

# Run as the unprivileged `nginx` user the base image already creates. Safe
# only because infra/nginx/default.conf binds 8080 (non-root cannot bind <1024);
# the matching upstream port change lives in infra/caddy/Caddyfile*. Verified
# end-to-end by building this image and running it standalone — see
# docs/security/AXEBOM_PHASE_11_APPS_WEB_DOCKERFILE_VERIFICATION_2026-12-29.md.
USER nginx
