# Task-Board — dev + prod orchestration.
# On Windows run via Git Bash, or use the npm-script equivalents (npm run up/down/...).
#
# Layout of this host (the VPS runs BOTH stacks on one Docker daemon):
#   dev  = docker-compose.yml            project task-board       env from .env
#   prod = docker-compose.prod.yml       project task-board-prod  env from .env AND .env.prod
# These are the only two Compose files. Opt-in stacks are PROFILES of them (dev: ws-load,
# billing-staging, kms, observability, crossregion; prod: recording, crossregion, routed) and
# are never part of a normal deploy. Load testing: `make ws-load-up` / `make ws-load-down`.
#
# Conventions:
#   service=<name>   scopes any dev-*/prod-* target to one service (empty = all)
#   env=prod         switches the shared utility targets (exec/clean) to prod
#   Destructive prod targets ask "Are you sure? [y/N]" and abort on anything
#   but "y" — including non-interactive runs, where read gets EOF.
SHELL := bash
.DEFAULT_GOAL := help
# Needed so the production-deploy macros below (DEPLOY_LIB, a `define` block of
# bash functions shared by prod-guard/prod-fetch/prod-deploy/etc.) run as ONE
# continuous shell script — without it, each NEWLINE that a `define` macro
# expands to starts a brand-new shell, so a function defined on one line is
# already gone by the next (verified: "greet: command not found" is exactly
# what that looks like). Audited safe for every OTHER existing recipe in this
# file: each already either uses backslash-continuation (already one shell) or
# is a sequence of independent, self-contained commands where one-shell-vs.-
# separate-shells makes no observable difference (confirmed by diffing `make
# -n` output for prod-down/prod-restart/clean/help before and after: byte
# identical).
.ONESHELL:

# ── Variables ────────────────────────────────────────────────────────────────
# This user isn't in the docker group on the VPS, so fall back to passwordless
# sudo when the daemon isn't reachable directly (dev laptops keep plain docker).
SUDO := $(shell docker info >/dev/null 2>&1 || echo sudo -n)

# Prod images are $(REGISTRY_PREFIX)/<svc>:$(IMAGE_TAG). Default to the last
# DEPLOYED tag (.deploy/last-good): the running containers were created from
# the pinned SHA tag, while .env.prod says `latest` — interpolating `latest`
# would make every `up`/`restart` want to recreate the whole stack.
# ':=' (not '?=') so this is computed exactly ONCE: a '?=' would let a
# pre-set environment variable (e.g. from sourcing .env.prod, which sets
# IMAGE_TAG=latest) silently win, and would re-run `cat` on every expansion,
# letting prod-up's --dry-run preview and its post-confirm `up` see different
# values if .deploy/last-good changes in between. An explicit
# `make ... IMAGE_TAG=x` on the command line still always wins over this.
# Left EMPTY (not defaulted to "latest") when .deploy/last-good is missing —
# it's git-ignored, so a fresh checkout hits this — so PROD_COMPOSE below
# fails loudly instead of silently targeting unmanaged :latest images.
IMAGE_TAG := $(shell cat .deploy/last-good 2>/dev/null)

# ── Registry / pull mode (migrated from scripts/deploy-prod.sh) ─────────────
# REGISTRY unset (default): every prod-* target, prod-deploy included, builds
# images on this host and tags them $(REGISTRY_PREFIX)/<svc>:$(IMAGE_TAG) —
# unchanged from before. REGISTRY set: a build VM (Jenkins) has already built
# and pushed images there under NAMESPACE, and prod-deploy PULLS instead of
# building (see "Production deployment" below, and the `nginx` service in
# docker-compose.prod.yml for what pull mode changes: the compose() helper exports
# NGINX_IMAGE / WEB_DIST_TARGET). REGISTRY_PREFIX now computes the same way
# deploy-prod.sh did, so it's pull-mode-aware everywhere, not just in
# prod-deploy. A literal `make ... REGISTRY_PREFIX=x` on the command line
# still always wins — Make command-line values can't be overridden by a plain
# `:=` in the file, so this stays backward compatible with any caller that set
# REGISTRY_PREFIX directly instead of via REGISTRY+NAMESPACE.
REGISTRY  ?=
NAMESPACE ?= blisswork
REGISTRY_PREFIX := $(if $(REGISTRY),$(REGISTRY)/$(NAMESPACE),task-board)

# PRELOADED=1: like pull mode, but nothing is pulled — the release's images are
# ALREADY in this host's Docker daemon as $(REGISTRY_PREFIX)/<svc>:$(IMAGE_TAG),
# put there by release-import / release-push (Makefile.release). prod-deploy
# then verifies they exist (and, when a manifest came with them, that every
# image ID matches it) instead of building or pulling, so this host runs the
# exact bits another host built. See docs/deployment/.
PRELOADED ?=

service ?=
env ?= dev
build_only ?= false
ifneq ($(filter-out dev prod,$(env)),)
$(error env must be 'dev' or 'prod' (got '$(env)'))
endif

DEV_COMPOSE  = $(SUDO) docker compose -f docker-compose.yml --env-file .env
# BOTH env files, in this order — .env.prod wins. .env alone leaves
# LIVEKIT_API_KEY/SECRET blank and every group call dies.
# $(or ...) only fires when PROD_COMPOSE is actually expanded (i.e. a prod-*
# target runs), so a missing IMAGE_TAG doesn't break `make help` or dev
# targets on a laptop that has no .deploy/ directory at all.
# (The conditional `-f docker-compose.extmail.yml` below is rollback compatibility only; see rust_apply_args.)
# Rust-first: the services `make prod-deploy` last left running their Rust build
# (.deploy/rust-active, written only after a fully healthy deploy) are layered in
# here too, so prod-up/prod-restart/prod-logs/... see the SAME service definitions
# the deploy ran. Without this, `make prod` would try to put the legacy image back.
RUST_ACTIVE_NOW := $(shell cat .deploy/rust-active 2>/dev/null)
PROD_COMPOSE = $(SUDO) env IMAGE_TAG=$(or $(IMAGE_TAG),$(error IMAGE_TAG not set - no .deploy/last-good on this checkout and none passed; run with IMAGE_TAG=<sha> explicitly)) REGISTRY_PREFIX=$(REGISTRY_PREFIX)$(if $(DESKTOP_VERSION), DESKTOP_VERSION=$(DESKTOP_VERSION)) \
	docker compose --env-file .env --env-file .env.prod -f docker-compose.prod.yml$(if $(wildcard docker-compose.extmail.yml), -f docker-compose.extmail.yml)$(foreach s,$(RUST_ACTIVE_NOW), -f docker-compose.rust.d/$(s).yml)
COMPOSE = $(if $(filter prod,$(env)),$(PROD_COMPOSE),$(DEV_COMPOSE))

# ── Confirmation helper (destructive prod targets) ───────────────────────────
define confirm
	@printf '\n⚠  This is PRODUCTION — about to %s.\nAre you sure? [y/N] ' "$(1)"; \
	read -r ans; \
	if [ "$$ans" != "y" ]; then echo "Aborted — nothing was done."; exit 1; fi
endef

.PHONY: help env keys up wait seed demo logs ps down reset test check-migrations check-i18n check-office-readers check-jenkins-images check-ci-scripts check-alertmanager-prod check-node-tests \
	dev-up dev-down dev-restart dev-logs dev-ps dev-build dev-reset-db ws-load-up ws-load-down \
	prod-up prod-down prod-restart prod-logs prod-ps prod-build \
	prod-deploy prod-guard prod-env-check prod-fetch prod-deploy-images prod-deploy-core \
	prod-deploy-web prod-health prod-smoke prod-rollback prod-prune \
	prod-rust-status prod-fallback prod-rust-enable \
	dev prod web-dev web-build web-release desktop-dev desktop-build desktop-release \
	desktop-release-macos desktop-release-macos-smoketest desktop-publish-macos-testing \
	desktop-release-local desktop-build-local desktop-check desktop-verify-published \
	desktop-release-macos-local desktop-build-macos-local \
	exec clean prune

help:
	@echo "Task-Board targets   (service=<name> scopes to one service; empty = all)"
	@echo ""
	@echo "Dev stack (docker-compose.yml + .env — no confirmation):"
	@echo "  make dev          - dev-up + wait until healthy + status"
	@echo "  make dev-up       - start the dev stack (or one service)"
	@echo "  make dev-down     - stop it"
	@echo "  make ws-load-up   - isolated WebSocket load-test stack (profile ws-load, project ws-load-test)"
	@echo "  make ws-load-down - stop it (keeps its throwaway Postgres volume)"
	@echo "  make dev-restart  - restart it"
	@echo "  make dev-logs     - tail logs"
	@echo "  make dev-ps       - container status"
	@echo "  make dev-build    - build images"
	@echo "  make dev-reset-db - delete ALL dev volumes (fresh DB; whole stack only,"
	@echo "                      service= is rejected; also wipes dev media blobs)"
	@echo ""
	@echo "Prod stack (docker-compose.prod.yml + .env + .env.prod — gated where destructive):"
	@echo "  make prod         - prod-up (start whatever IMAGE_TAG is already deployed,"
	@echo "                      from .deploy/last-good) + status. Does NOT pull new code"
	@echo "                      or images — for that, see 'make prod-deploy' below."
	@echo "  make prod-up      - start; scoped to service=X runs directly (--no-deps),"
	@echo "                      except web-builder which CONFIRMS first"
	@echo "                      (one-shot that publishes to the live site);"
	@echo "                      the no-service form shows a dry-run, then asks"
	@echo "  make prod-down    - CONFIRM, then down       (no service = whole site!)"
	@echo "  make prod-restart - CONFIRM, then restart (no service = every RUNNING"
	@echo "                      service; stopped one-shots are left alone)"
	@echo "  make prod-logs    - tail logs (read-only, direct)"
	@echo "  make prod-ps      - container status"
	@echo "  make prod-build   - build images, tagged IMAGE_TAG=<git HEAD>[-dirty]"
	@echo "                      unless overridden with IMAGE_TAG=x on the command"
	@echo "                      line; refuses to overwrite the deployed/rollback tag"
	@echo ""
	@echo "Production DEPLOYMENT (the single source of truth — no scripts/deploy-prod.sh"
	@echo "any more; this IS the deploy runbook, reviewable and runnable by hand):"
	@echo "  make prod-deploy  - full deploy: guard, lock, git fetch+ff-only, build OR"
	@echo "                      pull images (REGISTRY=host set = pull), roll core"
	@echo "                      services, rebuild+publish the web bundle, wait for"
	@echo "                      health, smoke test, save .deploy/last-good, prune old"
	@echo "                      image tags — auto rollback to the previous known-good"
	@echo "                      version on ANY failure. Runs unattended (CI/Jenkins),"
	@echo "                      so unlike other prod-* targets it does NOT prompt."
	@echo "                      On branch Prod-Sid with a clean tree only, unless:"
	@echo "                        DEPLOY_ALLOW_DIRTY=1   skip the branch/clean-tree guard"
	@echo "                        IMAGE_TAG=<tag>        deploy this exact tag, not HEAD"
	@echo "                        REGISTRY=<host>        pull-mode; also needs NAMESPACE"
	@echo "                        RELEASE_MANIFEST=<f>   deploy that release by image DIGEST (also needs"
	@echo "                                               RELEASE_MANIFEST_SHA256); auto-rollback restores the"
	@echo "                                               previous release's digests — see docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md §9"
	@echo "                        HEALTH_TIMEOUT=<secs>  default 60, capped at 60"
	@echo "                        KEEP_IMAGE_TAGS=<n>    default 2 (current + 1 previous), per service"
	@echo "  make prod-guard   - just the branch + clean-tree check (no changes made)"
	@echo "  make prod-fetch   - just fetch + fast-forward-only merge to origin/Prod-Sid"
	@echo "  make prod-health  - just poll HEALTH_TIMEOUT for every core service healthy"
	@echo "  make prod-smoke   - just the HTTPS + real-browser smoke test"
	@echo "  make prod-rollback- redeploy .deploy/last-good's image tag right now (does"
	@echo "                      NOT touch git state — only prod-deploy's automatic,"
	@echo "                      failure-triggered rollback resets the checkout too)"
	@echo "  make prod-prune   - delete SHA-tagged images beyond current + 1 previous"
	@echo "                      prod-deploy PRELOADED=1 uses images already on this host"
	@echo "                      (loaded by release-import/-push) instead of building"
	@echo ""
	@echo "Rust-first (docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md §10) - prod-deploy runs the Rust build of"
	@echo "  $(RUST_DEFAULT_SERVICES)"
	@echo "  and falls back to the Go/Python image PER SERVICE if a Rust image fails to build"
	@echo "  or does not become healthy. RUST_SERVICES=\"a b\" picks the set, RUST_SERVICES=none = all legacy."
	@echo "  make prod-rust-status           - which image each service is running now"
	@echo "  make prod-fallback service=X    - put X back on Go/Python now and keep it there"
	@echo "  make prod-rust-enable service=X - lift that pin (next prod-deploy builds Rust again)"
	@echo ""
	@echo "One release, many domains (Makefile.release; targets in infra/deploy/targets.conf):"
	@echo "  make release-build   - build every image ONCE (RELEASE_TAG=<tag>, default HEAD)"
	@echo "                         and write .deploy/releases/<tag>/manifest.txt"
	@echo "  make release-sync    - deploy that release to every target, verify each domain"
	@echo "                         over HTTPS, record status.json; non-zero unless ALL match"
	@echo "                         DRY_RUN=1 shows the plan only"
	@echo "  make release-status  - read-only: version/health of every domain, in-sync or not"
	@echo "  make release-export / release-import BUNDLE=<dir>  - move a release by file"
	@echo "  make release-rollback TARGET=<name> ROLLBACK_TAG=<tag>"
	@echo ""
	@echo "Client apps (desktop is Electron; mobile = the responsive web app, no native workspace):"
	@echo "  make web-dev          - Vite dev server for the web app"
	@echo "  make web-build        - production build of the web app (local only,"
	@echo "                          does NOT publish — see web-release for that)"
	@echo "  make web-release      - CONFIRM, then rebuild the web bundle from the"
	@echo "                          working tree, PUBLISH it, and recreate nginx so"
	@echo "                          it's actually served"
	@echo "  make desktop-dev      - run the desktop app against the dev stack"
	@echo "  make desktop-build    - package installers with HOST tooling (NOT the release"
	@echo "                          environment — never use its output for a release;"
	@echo "                          use desktop-build-local)"
	@echo "  make desktop-build-local - build Linux+Windows in the pinned image and run EVERY"
	@echo "                          release check (artifacts, all 8 fuses, packaged renderer),"
	@echo "                          WITHOUT publishing. No prompt; downloads mounted read-only."
	@echo "                          Output: apps/desktop/release. DESKTOP_VERSION=x.y.z optional."
	@echo "  make desktop-check    - read-only: re-run the release checks (artifacts, all 8"
	@echo "                          fuses, packaged renderer) on the existing apps/desktop/release"
	@echo "  make desktop-verify-published - read-only: confirm the PUBLIC feed serves an"
	@echo "                          intact release (version, sha512, sha256, bytes == disk)."
	@echo "                          DESKTOP_VERSION=x.y.z sets the expected version."
	@echo "  make desktop-release  - check gh/auth/workflow, then dispatch release.yml;"
	@echo "                          type RELEASE to confirm a normal publishing release"
	@echo "                          build_only=true runs validation without signing/publishing"
	@echo "  make desktop-release-local - CONFIRM, then build Linux+Windows(Wine) installers"
	@echo "                          inside the pinned known-good build image (not whatever"
	@echo "                          Wine/Node happen to be host-installed — portable across"
	@echo "                          a VPS->VM move) and PUBLISH them to the live downloads"
	@echo "                          dir (unsigned; macOS skipped — Apple requires a .dmg be"
	@echo "                          built+signed on macOS itself). Run"
	@echo "                          scripts/setup-desktop-build-env.sh once per host first."
	@echo "                          BACKUP_RETENTION=n (default 3) sets backups kept;"
	@echo "                          DESKTOP_VERSION=x.y.z overrides the auto patch bump;"
	@echo "  make desktop-release-macos - build UNSIGNED macOS .app + .zip (x64+arm64) from"
	@echo "                          this Linux host, same pinned build image, THEN validate"
	@echo "                          and publish both testing zips live and verify them over"
	@echo "                          HTTPS. Dev/smoke-test only, never production (no DMG, no"
	@echo "                          signing, no notarization). Build output:"
	@echo "                          release-macos-linux-build/. See"
	@echo "                          docs/macos/MACOS_LINUX_APP_PACKAGING.md."
	@echo "  make desktop-release-macos-smoketest - build only (no publish), smoke-test-labeled"
	@echo "                          artifacts."
	@echo "  make desktop-publish-macos-testing - (re-)publish an already-built"
	@echo "                          release-macos-linux-build/ output without rebuilding."
	@echo "                          DEST/BUILD_DIR/DOMAINS override the publish/verify dirs."
	@echo "  make desktop-release-macos-local - REAL production macOS release. Must run ON"
	@echo "                          an Apple Silicon Mac (fails fast otherwise) — builds,"
	@echo "                          signs and notarizes natively, no GitHub Actions, no VPS"
	@echo "                          build step. CONFIRM, then publishes to the live downloads"
	@echo "                          dir (reused scripts/publish-desktop.sh — DEST must already"
	@echo "                          be reachable as a real local path, e.g. sshfs-mounted)."
	@echo "                          Needs MAC_CSC_LINK, MAC_CSC_KEY_PASSWORD, APPLE_ID,"
	@echo "                          APPLE_APP_SPECIFIC_PASSWORD, APPLE_TEAM_ID in the local"
	@echo "                          shell env. See docs/DESKTOP_RELEASE.md."
	@echo "  make desktop-build-macos-local - same build+sign+notarize+verify, on a Mac,"
	@echo "                          WITHOUT publishing. No prompt. Output: apps/desktop/release."
	@echo ""
	@echo "Utilities:"
	@echo "  make exec service=X [env=prod]   - shell inside a running container"
	@echo "  make clean [service=X] [env=prod] - remove stopped containers of the"
	@echo "                                       chosen stack, or just one service"
	@echo "  make prune  - prune dangling images + build cache on the shared Docker"
	@echo "                daemon (never -a: rollback tags must survive); affects"
	@echo "                BOTH stacks — service=/env= have no effect here"
	@echo ""
	@echo "Legacy dev shortcuts: env keys up wait seed demo logs ps down reset test"

# ── Dev targets (no confirmation — safe zone) ────────────────────────────────
dev-up: env keys
	$(DEV_COMPOSE) up -d $(service)

# Scoped stop uses `stop`+`rm -f`, NOT `down <service>`: `down` always also
# tries to remove the shared project network, which fails (network still in
# use by other running services) and makes the scoped call exit non-zero
# even though the target container stopped correctly. `down` with no
# service is still used for the full teardown, where removing the network
# is exactly what's wanted.
dev-down:
ifeq ($(service),)
	$(DEV_COMPOSE) down
else
	$(DEV_COMPOSE) stop $(service)
	$(DEV_COMPOSE) rm -f $(service)
endif

dev-restart:
	$(DEV_COMPOSE) restart $(service)

dev-logs:
	$(DEV_COMPOSE) logs -f --tail=200 $(service)

dev-ps:
	$(DEV_COMPOSE) ps $(service)

dev-build:
	$(DEV_COMPOSE) build $(service)

# Isolated WebSocket load-test stack (docker-compose.yml, profile `ws-load`). Project name `ws-load-test` is
# REQUIRED: the tools in rust-services/tools/ws-load address ws-load-test-<name>-1 and refuse any other project.
# Naming the three entry services is what keeps the dev stack (services without a profile are always enabled)
# from coming up with it; everything else in the stack is a depends_on of the gateway. Configuration (WS_LOAD_KEYS_DIR,
# WS_GATEWAY_PORT) is read from .env; generate the throwaway keys first with
# `python3 rust-services/tools/ws-load/gen-test-keys.py`.
WS_LOAD_COMPOSE = $(SUDO) docker compose -p ws-load-test -f docker-compose.yml --env-file .env --profile ws-load
ws-load-up:
	$(WS_LOAD_COMPOSE) up -d --build ws-load-gateway ws-load-messaging-stub ws-load-postgres

# Plain `down` (no volume flag): the throwaway Postgres volume survives. Add the volume flag by hand to drop it.
ws-load-down:
	$(WS_LOAD_COMPOSE) down

dev-reset-db:
	@test -z "$(service)" || { echo "dev-reset-db always wipes ALL dev volumes (compose can't scope named-volume deletion to one service) — run without service="; exit 1; }
	$(DEV_COMPOSE) down -v
	@echo "Dev volumes deleted — next dev-up starts with a fresh database."

# ── Prod targets (danger zone) ───────────────────────────────────────────────
# A bare `up` on the prod file re-runs web-builder (rebuilds the live web
# bundle) and sweeps the whole observability stack, so the no-service form
# previews with --dry-run and asks first. A scoped up uses --no-deps so
# starting one service can't recreate its dependency chain.
prod-up:
ifeq ($(service),)
	$(PROD_COMPOSE) up -d --no-build --dry-run
	$(call confirm,bring up / recreate the ENTIRE prod stack as previewed above)
	$(PROD_COMPOSE) up -d --no-build
else ifneq ($(filter web-builder,$(service)),)
	$(call confirm,run web-builder - this REBUILDS from the working tree and PUBLISHES the result to the live site)
	$(PROD_COMPOSE) up -d --no-build --no-deps $(service)
else
	$(PROD_COMPOSE) up -d --no-build --no-deps $(service)
endif

prod-down:
	$(call confirm,take DOWN $(if $(service),service $(service),the WHOLE site - every prod container))
ifeq ($(service),)
	$(PROD_COMPOSE) down
else
	$(PROD_COMPOSE) stop $(service)
	$(PROD_COMPOSE) rm -f $(service)
endif

# Unscoped restart is limited to currently-RUNNING services: `compose restart`
# also (re)starts exited containers, and the prod file's one-shots
# (web-builder, kafka-init) sit Exited(0) between deploys — an unscoped
# restart would silently re-run web-builder and republish the live web
# bundle from the working tree as a side effect of what the operator
# confirmed as "restart". If nothing is running at all (e.g. right after a
# prod-down), skip instead of falling through to a bare `restart` with no
# service args — compose then targets EVERY service, one-shots included.
prod-restart:
	$(call confirm,restart $(if $(service),service $(service),every currently-RUNNING prod service (stopped one-shots like web-builder/kafka-init are left alone)))
	@target="$(service)"; \
	[ -n "$$target" ] || target="$$($(PROD_COMPOSE) ps --services --status running)"; \
	if [ -z "$$target" ]; then echo "Nothing running — skipping."; exit 0; fi; \
	echo "+ $(PROD_COMPOSE) restart $$target"; \
	$(PROD_COMPOSE) restart $$target

prod-logs:
	$(PROD_COMPOSE) logs -f --tail=200 $(service)

prod-ps:
	$(PROD_COMPOSE) ps $(service)

# Only auto-derive the build tag from git HEAD when IMAGE_TAG still holds its
# file-origin default (.deploy/last-good) — an explicit
# `IMAGE_TAG=x make prod-build` (command-line origin) already wins over any
# assignment in this file regardless, this just keeps the intent explicit.
# '-dirty' suffix: this box's working tree sits dirty between deploys, and a
# clean HEAD tag can equal .deploy/last-good — building then would silently
# retag the currently-deployed/rollback image with different bits.
ifeq ($(origin IMAGE_TAG),file)
prod-build: IMAGE_TAG = $(shell git rev-parse --short HEAD 2>/dev/null || echo latest)$(shell git diff --quiet HEAD 2>/dev/null || echo -dirty)
endif
prod-build:
	@[ "$(IMAGE_TAG)" != "$$(cat .deploy/last-good 2>/dev/null)" ] || { echo "refusing to overwrite the deployed/rollback tag $(REGISTRY_PREFIX)/<svc>:$(IMAGE_TAG) - commit first, or pass IMAGE_TAG=<explicit-tag>"; exit 1; }
	$(PROD_COMPOSE) build $(service)
	@echo "Built $(if $(service),$(service),all images) as $(REGISTRY_PREFIX)/<svc>:$(IMAGE_TAG)."
	@echo "Deploy stays manual — see 'make prod-deploy' (make help)."

# ── Production DEPLOYMENT (migrated from scripts/deploy-prod.sh — this is now
#    the ONLY implementation; that script no longer exists) ──────────────────
#
# Same guarantees the script had: refuses a dirty tree or the wrong branch,
# serializes concurrent runs with flock, fast-forward-only git sync (never a
# destructive reset except inside the FAILURE-triggered rollback, which resets
# only back to the commit this same run started from), SHA-tagged images with
# a `latest` alias kept pointing at whatever's actually live, a health gate
# with a real per-container poll (handles replicas), a real-browser smoke
# test, automatic rollback on any failure, and bounded image retention.
#
# Design note: this file cannot literally run the script — "do not create
# another deployment script" is a hard constraint — so the logic lives here as
# a `define` block of bash FUNCTIONS (DEPLOY_LIB), textually inlined into each
# target's recipe. That gives every target below its own independent,
# self-contained shell invocation (needed for prod-deploy's `trap ... ERR` to
# reliably catch a failure anywhere in the pipeline and roll back — Make's own
# per-line error handling can't do that), while still sharing one copy of each
# function's logic instead of N copies.
DEPLOY_LOCK_FILE     := /tmp/blisswork-deploy.lock
DEPLOY_STATE_DIR     := .deploy
DEPLOY_LAST_GOOD     := $(DEPLOY_STATE_DIR)/last-good
# Hard ceiling for every health gate in the deploy (deploy_wait_healthy clamps to
# it, so HEALTH_TIMEOUT can lower but never raise it). A startup failure that is
# going to happen shows up well inside this; a restart loop is caught earlier.
HEALTH_TIMEOUT_MAX   := 60
HEALTH_TIMEOUT       ?= 60
# Image retention policy — ONE source for both prune paths below:
#   1 current image + at most 1 previous image (the rollback target) per service.
# KEEP_IMAGE_TAGS (SHA tags) and KEEP_RELEASES (digest releases) default to the
# total; override either on the command line only deliberately.
MAX_CURRENT_IMAGES        := 1
MAX_PREVIOUS_IMAGES       := 1
MAX_TOTAL_IMAGE_VERSIONS  := $(shell echo $$(($(MAX_CURRENT_IMAGES) + $(MAX_PREVIOUS_IMAGES))))
KEEP_IMAGE_TAGS      ?= $(MAX_TOTAL_IMAGE_VERSIONS)
# ── Digest ("release manifest") deploys ──────────────────────────────────────
# `make prod-deploy REGISTRY=… NAMESPACE=… IMAGE_TAG=<sha> RELEASE_MANIFEST=<file>
# RELEASE_MANIFEST_SHA256=<hex>` deploys the COMPLETE image set named in a
# manifest produced by the Jenkins pipeline (scripts/ci/release-manifest.mjs):
# every service runs image@sha256:<digest>, never a tag. The previous release's
# manifest is what an automatic rollback restores — by digest, with no build and
# no tag lookup. Without RELEASE_MANIFEST nothing here changes.
RELEASE_MANIFEST        ?=
RELEASE_MANIFEST_SHA256 ?=
KEEP_RELEASES           ?= $(MAX_TOTAL_IMAGE_VERSIONS)
# Matches /home/ubuntu/BlissWork/downloads-backup's existing retention.
# Override with BACKUP_RETENTION=n on the command line.
BACKUP_RETENTION     ?= 3

# Keep these sets in sync with docker-compose.prod.yml by hand. The core set
# intentionally excludes nginx and caddy: nginx depends on web-builder, and
# caddy depends on nginx plus the app services, so both edges are rolled only
# after the web bundle and core health gates have passed.
DEPLOY_BUILT_SERVICES  := auth-svc email-worker task-svc notification-svc doc-converter messaging-svc integrations-svc telemetry-svc sticky-svc sticky-relay ws-gateway graph-gw caddy
DEPLOY_SHA_IMAGES      := auth-svc email-worker task-svc notification-svc doc-converter messaging-svc integrations-svc telemetry-svc sticky-svc sticky-relay ws-gateway graph-gw caddy-waf
DEPLOY_HEALTH_SERVICES := postgres auth-svc task-svc notification-svc doc-converter messaging-svc integrations-svc telemetry-svc sticky-svc sticky-relay ws-gateway graph-gw nginx caddy
DEPLOY_CORE_SERVICES   := postgres redis kafka kafka-init livekit coturn clamav auth-svc email-worker task-svc notification-svc doc-converter messaging-svc integrations-svc telemetry-svc sticky-svc sticky-relay ws-gateway graph-gw
DEPLOY_CORE_HEALTH_SERVICES := postgres auth-svc task-svc notification-svc doc-converter messaging-svc integrations-svc telemetry-svc sticky-relay sticky-svc ws-gateway graph-gw

# Deliberately EXCLUDES the observability stack (otel-collector, prometheus,
# the exporters, cadvisor, alertmanager, tempo, loki, grafana) — none of those
# declare a compose `profiles:` key, so an unscoped `up -d` over the whole
# file would sweep them into every deploy. Also excludes delivery-svc
# (`profiles: [routed]`), which is already opt-in and needs no listing here.
DEPLOY_COMPOSE_ARGS := --env-file .env --env-file .env.prod -f docker-compose.prod.yml

# ── Rust-first services, with a per-service Go/Python fallback ───────────────
# Each service listed here is built from rust-services/<svc>/Dockerfile and run
# from docker-compose.rust.d/<svc>.yml layered over docker-compose.prod.yml, under
# the SAME compose service name as its legacy twin (same env, network, replicas,
# Caddy upstream). If its Rust image fails to BUILD, or the Rust container does
# not become healthy at deploy time, only that service falls back to the legacy
# Go/Python image and the deploy carries on. See docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md §10.
#
# The default set is the six services that already run Rust in production. The legacy
# deltas of auth-svc, task-svc and notification-svc (complimentary
# subscriptions, billing sync, analytics all-time, topic resolution)
# were ported in b2accc77, but a port is not a validation: those three stay Go/Python
# by default (see below), as do:
#   messaging-svc  the Rust build refuses to boot with EXTMAIL_ENABLED=true (external
#                  mail is not ported) and .env.prod sets it; with 2 replicas a Rust
#                  attempt would take messaging down before the fallback.
#   ws-gateway     overlay + `healthcheck` command now exist (opt in with
#                  RUST_SERVICES="... ws-gateway"), but it is a singleton holding live
#                  websockets and the new command has never been compiled or run, so
#                  it is not a default yet.
#   auth-svc       pinned to Go/Python: the Rust port is not parity validated against the current Python
#                  behaviour (the AEIV subscription lifecycle, see the Rust auth-svc GUARD below).
#                  Re-add once ported AND compiled/tested. (BlissWork no longer has a donation feature.)
#   billing-svc    DECOMMISSIONED: no longer a compose service, so it has no Rust overlay either
#                  (docker-compose.rust.d/billing-svc.yml was removed; RUST_SERVICES naming it dies below).
#                  The rust-services/billing-svc crate is retained, undeployed. See BILLING_SVC_DECOMMISSIONING_REPORT.md.
#   task-svc,      2026-11-28 (auth remediation): REMOVED from the default again. The default is
#   notification-  exactly the six services already running Rust in production (.deploy/rust-active),
#   svc            so a plain `make prod-deploy` can never switch another service to Rust by itself.
#                  Their Rust ports (b2accc77) are not parity validated; opt in explicitly with
#                  RUST_SERVICES="<the default set> task-svc", one service at a time, only after its
#                  differential run is clean (docs/migration/rust/MIGRATION_STATUS.md §7).
# None of the Rust services is parity validated; the per-service fallback only
# catches a failed build or an unhealthy container, not a behavioural difference.
#
#   make prod-deploy                          Rust for the default set
#   make prod-deploy RUST_SERVICES="a b"      Rust for exactly these (order = rollout order)
#   make prod-deploy RUST_SERVICES=none       all Go/Python (the pre-Rust behaviour)
# Services pinned to legacy by `make prod-fallback` (.deploy/rust-disabled) are
# always skipped. Registry/preloaded (release-*) deploys are legacy-only.
RUST_DEFAULT_SERVICES := doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker
RUST_SERVICES ?= $(RUST_DEFAULT_SERVICES)
# ── Rust auth-svc GUARD ──────────────────────────────────────────────────────────────────────────────────────────────────────────────────
# Python auth-svc is the authoritative implementation of the AEIV subscription lifecycle (payment-evidence validation, expiry/grace/suspension,
# deletion safety). The Rust port has none of it (see docs/migration/rust/RUST_AUTH_SVC_GUARD.md) and would GRANT ACCESS Python denies, so it
# can never be selected by RUST_SERVICES, by RUST_DEFAULT_SERVICES or by the rust-active state file until an approval record exists:
# docs/migration/rust/RUST_AUTH_SVC_PARITY_APPROVAL.txt with non-empty `Approved-By:` and `Parity-Report:` lines (independent parity evidence).
# The file does not exist; creating it is a deliberate, reviewed act. Enforced here (parse time), in rust_apply_args below (deploy time) and by
# scripts/ci/check-rust-first.sh (CI). Do not weaken any of the three without the approval.
RUST_BLOCKED_SERVICES := auth-svc
RUST_AUTH_APPROVAL_FILE := docs/migration/rust/RUST_AUTH_SVC_PARITY_APPROVAL.txt
RUST_AUTH_APPROVED := $(shell grep -qE '^Approved-By:[[:space:]]*[^[:space:]]' $(RUST_AUTH_APPROVAL_FILE) 2>/dev/null && grep -qE '^Parity-Report:[[:space:]]*[^[:space:]]' $(RUST_AUTH_APPROVAL_FILE) 2>/dev/null && echo yes)
ifeq ($(RUST_AUTH_APPROVED),)
ifneq ($(filter $(RUST_BLOCKED_SERVICES),$(RUST_SERVICES) $(RUST_DEFAULT_SERVICES) $(RUST_ACTIVE_NOW)),)
$(error RUST AUTH-SVC GUARD: auth-svc may not run as Rust (RUST_SERVICES / RUST_DEFAULT_SERVICES / .deploy/rust-active names it) until $(RUST_AUTH_APPROVAL_FILE) records independent parity approval. See docs/migration/rust/RUST_AUTH_SVC_GUARD.md)
endif
endif
# Services whose legacy build has an HTTP rate limiter (slowapi fixed window, per caller AND per route, keys `LIMITER/<caller>/<endpoint>/<n>/1/minute`).
# The Rust limiter is a different model (one counter per caller across routes, different key text), so Rust and legacy replicas of the same service
# can NOT share budgets: a mixed fleet would let a caller consume up to double the limit (D-06). For these the rollout therefore DRAINS (stops) the
# running replicas before starting the other implementation instead of recreating them one at a time. Cost: a short per-service outage (until the new
# replicas are healthy; longer if the Rust build fails and the fallback has to start). RUST_DRAIN_SERVICES="" restores one-by-one recreation.
RUST_DRAIN_SERVICES ?= auth-svc task-svc telemetry-svc integrations-svc sticky-svc notification-svc
DEPLOY_RUST_SERVICES := $(if $(or $(REGISTRY),$(PRELOADED)),,$(filter-out none,$(RUST_SERVICES)))

define DEPLOY_LIB
log()  { printf '\n\033[1;36m▶ %s\033[0m\n' "$$*"; }
warn() { printf '\033[1;33m! %s\033[0m\n' "$$*" >&2; }
die()  { printf '\033[1;31m✗ %s\033[0m\n' "$$*" >&2; exit 1; }

DEPLOY_LOCK_FILE="$(DEPLOY_LOCK_FILE)"
DEPLOY_LAST_GOOD="$(DEPLOY_LAST_GOOD)"
DEPLOY_STATE_DIR="$(DEPLOY_STATE_DIR)"
REGISTRY_PREFIX="$(REGISTRY_PREFIX)"
PULL_MODE=$(if $(or $(REGISTRY),$(PRELOADED)),1,0)
PRELOADED=$(if $(PRELOADED),1,0)
HEALTH_TIMEOUT="$(HEALTH_TIMEOUT)"
HEALTH_TIMEOUT_MAX="$(HEALTH_TIMEOUT_MAX)"
KEEP_IMAGE_TAGS="$(KEEP_IMAGE_TAGS)"
RELEASE_MANIFEST="$(RELEASE_MANIFEST)"
RELEASE_MANIFEST_SHA256="$(RELEASE_MANIFEST_SHA256)"
KEEP_RELEASES="$(KEEP_RELEASES)"
# The helper is copied OUT of the git tree (rel_init_tool), because an automatic
# rollback resets the checkout to an older commit that may not contain it.
RELEASE_TOOL="$$DEPLOY_STATE_DIR/tools/release-manifest.mjs"
[ -f "$$RELEASE_TOOL" ] || RELEASE_TOOL="scripts/ci/release-manifest.mjs"
RELEASE_COMPOSE_FILE=""        # generated image@digest override; empty = tag-based (legacy) deploy
RELEASE_ACTIVE_MANIFEST=""     # the manifest whose digests compose currently points at
RELEASE_PREV_MANIFEST=""       # what an automatic rollback restores (empty = tag rollback)
RELEASE_ID=""
COMPOSE_ARGS=($(DEPLOY_COMPOSE_ARGS))
BUILT_SERVICES=($(DEPLOY_BUILT_SERVICES))
SHA_TAGGED_IMAGES=($(DEPLOY_SHA_IMAGES))
HEALTH_SERVICES=($(DEPLOY_HEALTH_SERVICES))
CORE_HEALTH_SERVICES=($(DEPLOY_CORE_HEALTH_SERVICES))
CORE_SERVICES=($(DEPLOY_CORE_SERVICES))

# ── Rust-first (see DEPLOY_RUST_SERVICES in the Makefile) ────────────────────
# RUST_ACTIVE = services that run their Rust build in THIS invocation. It only
# ever shrinks (rust_drop) as builds/health checks fall back to Go/Python.
# COMPOSE_ARGS always mirrors it, so compose() sees the same truth.
RUST_STATE_FILE="$$DEPLOY_STATE_DIR/rust-active"        # services left running Rust by the last good deploy
RUST_DISABLED_FILE="$$DEPLOY_STATE_DIR/rust-disabled"   # services an operator pinned to Go/Python
RUST_ACTIVE=($(DEPLOY_RUST_SERVICES))
BASE_COMPOSE_ARGS=("$${COMPOSE_ARGS[@]}")

# Stop every running replica of $1 (the OTHER implementation, $2) when it has an incompatible rate limiter (RUST_DRAIN_SERVICES), so Rust and
# legacy replicas never serve at the same time. No-op for services without one.
rust_drain() {
	local svc="$$1" other="$$2"
	case " $(RUST_DRAIN_SERVICES) " in *" $$svc "*) ;; *) return 0 ;; esac
	log "Draining $$other replicas of $$svc before starting the other implementation (rate-limit buckets are not shared, D-06)"
	compose stop "$$svc" || warn "could not stop $$svc; continuing (a brief mixed fleet is possible)"
}

rust_in_active() {
	local s
	for s in "$${RUST_ACTIVE[@]}"; do [ "$$s" = "$$1" ] && return 0; done
	return 1
}

rust_apply_args() {
	local s
	COMPOSE_ARGS=("$${BASE_COMPOSE_ARGS[@]}")
	# ROLLBACK COMPATIBILITY ONLY. External mail (ClamAV + messaging-svc EXTMAIL_* env) now lives in
	# docker-compose.prod.yml itself, so on a current checkout this file does not exist and this is a
	# no-op. A rollback that resets to a commit from BEFORE the 2026-12-07 consolidation checks out
	# that commit's separate overlay, and without it compose would drop clamav (orphan removal) and
	# messaging-svc's EXTMAIL_* env. Only if present in THIS checkout, so compose is never pointed at
	# a file that is not there.
	if [ -f docker-compose.extmail.yml ]; then
		COMPOSE_ARGS+=(-f docker-compose.extmail.yml)
	fi
	for s in "$${RUST_ACTIVE[@]}"; do
		if [ "$$s" = "auth-svc" ] && [ -z "$(RUST_AUTH_APPROVED)" ]; then
			die "RUST AUTH-SVC GUARD: auth-svc may not run as Rust: $(RUST_AUTH_APPROVAL_FILE) has no parity approval (docs/migration/rust/RUST_AUTH_SVC_GUARD.md)."
		fi
		[ -f "docker-compose.rust.d/$$s.yml" ] || die "RUST_SERVICES names '$$s' but docker-compose.rust.d/$$s.yml does not exist."
		COMPOSE_ARGS+=(-f "docker-compose.rust.d/$$s.yml")
	done
	# Release (digest) pinning goes LAST so its `image:` lines win over every
	# tag-based one above.
	if [ -n "$$RELEASE_COMPOSE_FILE" ]; then
		COMPOSE_ARGS+=(-f "$$RELEASE_COMPOSE_FILE")
	fi
}

# Stop treating $1 as a Rust service for the rest of this run.
rust_drop() {
	local s keep=()
	for s in "$${RUST_ACTIVE[@]}"; do [ "$$s" = "$$1" ] || keep+=("$$s"); done
	RUST_ACTIVE=("$${keep[@]}")
	rust_apply_args
}

# Words from a state file, one per service; missing/empty file = none.
rust_read_list() { [ -f "$$1" ] && tr -s ' \t\n' ' ' < "$$1" || true; }

rust_write_list() {
	local file="$$1"; shift
	mkdir -p "$$DEPLOY_STATE_DIR"
	printf '%s\n' "$$*" > "$$file.tmp.$$$$"
	mv -f "$$file.tmp.$$$$" "$$file"
}

rust_init() {
	local s keep=() disabled
	disabled=" $$(rust_read_list "$$RUST_DISABLED_FILE") "
	for s in "$${RUST_ACTIVE[@]}"; do
		if [[ "$$disabled" == *" $$s "* ]]; then
			warn "$$s is pinned to its Go/Python image ($$RUST_DISABLED_FILE); skipping its Rust build. 'make prod-rust-enable service=$$s' undoes this."
		else
			keep+=("$$s")
		fi
	done
	RUST_ACTIVE=("$${keep[@]}")
	rust_apply_args
}
rust_init

# IMAGE_TAG must reach compose EXPLICITLY: sudo sanitizes the environment, so
# a merely-exported IMAGE_TAG silently does not survive `sudo docker compose`
# and compose falls back to the IMAGE_TAG in .env (`latest`). Not cosmetic —
# it is what breaks rollback (the previous tag would never actually apply).
compose() {
	# Pull / preloaded mode: nginx serves the web bundle FROM the registry image instead of from the
	# web_dist volume a host-side web-builder filled. docker-compose.prod.yml's `nginx` reads these two
	# variables (formerly the docker-compose.registry.yml overlay); unset = host-build, as before.
	# WEB_DIST_TARGET moves the web_dist mount away from /usr/share/nginx/html so it cannot shadow the
	# bundle baked into the image.
	local web_env=()
	if [ "$$PULL_MODE" = "1" ]; then
		web_env=(NGINX_IMAGE="$$REGISTRY_PREFIX/web:$${IMAGE_TAG:-latest}" WEB_DIST_TARGET=/srv/web_dist-unused)
	fi
	$(SUDO) env IMAGE_TAG="$${IMAGE_TAG:-latest}" REGISTRY_PREFIX="$$REGISTRY_PREFIX" $${web_env[@]+"$${web_env[@]}"} \
		docker compose "$${COMPOSE_ARGS[@]}" "$$@"
}

# ── Release (digest) deploys — see RELEASE_MANIFEST above ────────────────────
rel_mode() { [ -n "$$RELEASE_MANIFEST" ]; }
rel_init_tool() {
	[ -f scripts/ci/release-manifest.mjs ] || die "scripts/ci/release-manifest.mjs is missing from this checkout; cannot deploy a release manifest."
	mkdir -p "$$DEPLOY_STATE_DIR/tools"
	cp -f scripts/ci/release-manifest.mjs "$$DEPLOY_STATE_DIR/tools/release-manifest.mjs.tmp.$$$$"
	mv -f "$$DEPLOY_STATE_DIR/tools/release-manifest.mjs.tmp.$$$$" "$$DEPLOY_STATE_DIR/tools/release-manifest.mjs"
	RELEASE_TOOL="$$DEPLOY_STATE_DIR/tools/release-manifest.mjs"
}
rel_field() { node "$$RELEASE_TOOL" field --manifest "$$1" --key "$$2"; }

# The image production runs for IMAGE name $1: the manifest's DIGEST while a
# release is active, otherwise the <prefix>/<name>:<tag> reference as before.
deploy_image_ref() {
	local d
	if [ -n "$$RELEASE_ACTIVE_MANIFEST" ]; then
		d="$$(rel_field "$$RELEASE_ACTIVE_MANIFEST" "images.$$1.digest")" || die "release manifest has no digest for image '$$1'."
		printf '%s/%s@%s' "$$REGISTRY_PREFIX" "$$1" "$$d"
	else
		printf '%s/%s:%s' "$$REGISTRY_PREFIX" "$$1" "$$IMAGE_TAG"
	fi
}

# Write the compose override that pins every service to its manifest digest and
# put it on COMPOSE_ARGS. $1 = manifest, $2 = file to write. The override only
# names services the CURRENT compose files define (checked with the override
# cleared first), so a rollback to an older commit can never invent a service.
rel_gen_override() {
	local defined
	RELEASE_COMPOSE_FILE=""; rust_apply_args
	defined="$$(compose --profile '*' config --services | tr '\n' ' ')"
	[ -n "$$defined" ] || die "release: compose reports no services; refusing to build a digest override."
	node "$$RELEASE_TOOL" compose-override --manifest "$$1" --defined "$$defined" --out "$$2"
	RELEASE_COMPOSE_FILE="$$2"; rust_apply_args
}

# Candidate release: verify it, keep a copy under .deploy/releases/<id>/, and
# switch compose to its digests.
rel_prepare() {
	local dir reg="$$REGISTRY_PREFIX"
	[ "$$PULL_MODE" = "1" ] && [ "$$PRELOADED" != "1" ] || die "RELEASE_MANIFEST needs REGISTRY=<host> (pull mode) and cannot be combined with PRELOADED=1."
	[ -f "$$RELEASE_MANIFEST" ] || die "release manifest '$$RELEASE_MANIFEST' does not exist."
	[ -n "$$RELEASE_MANIFEST_SHA256" ] || die "RELEASE_MANIFEST_SHA256 is required: the manifest must be integrity-checked after transfer."
	[ "$$(sha256sum "$$RELEASE_MANIFEST" | cut -d' ' -f1)" = "$$RELEASE_MANIFEST_SHA256" ] || die "release manifest checksum mismatch — the file was altered or truncated in transit. Nothing was deployed."
	node "$$RELEASE_TOOL" validate --manifest "$$RELEASE_MANIFEST" --commit "$$(git rev-parse HEAD)" \
		--registry "$${reg%%/*}" --namespace "$${reg#*/}" --require-eligible \
		--images "$${SHA_TAGGED_IMAGES[*]} web" || die "release manifest rejected; no production service was changed."
	RELEASE_ID="$$(rel_field "$$RELEASE_MANIFEST" release_id)"
	dir="$$DEPLOY_STATE_DIR/releases/$$RELEASE_ID"
	mkdir -p "$$dir"
	cp -f "$$RELEASE_MANIFEST" "$$dir/manifest.json.tmp.$$$$"
	mv -f "$$dir/manifest.json.tmp.$$$$" "$$dir/manifest.json"
	RELEASE_ACTIVE_MANIFEST="$$dir/manifest.json"
	rel_gen_override "$$RELEASE_ACTIVE_MANIFEST" "$$dir/docker-compose.release.yml"
	log "Release $$RELEASE_ID: every service pinned to an image digest ($$dir/docker-compose.release.yml)"
}

# The manifest an automatic rollback should restore: the release recorded by the
# last good deploy — but only while it is still THE last good one (its recorded
# image tag equals $1), so a later non-release deploy can never make us
# "roll back" to something older.
rel_resolve_prev() {
	local tag="$$1" rec id="" rtag="" f
	RELEASE_PREV_MANIFEST=""
	[ "$$PULL_MODE" = "1" ] && [ "$$PRELOADED" != "1" ] && [ -n "$$tag" ] || return 0
	rec="$$(cat "$$DEPLOY_STATE_DIR/last-good-release" 2>/dev/null || true)"
	read -r id rtag <<<"$$rec" || true
	f="$$DEPLOY_STATE_DIR/releases/$${id:-none}/manifest.json"
	if [ -n "$$id" ] && [ "$$rtag" = "$$tag" ] && [ -f "$$f" ] \
			&& [ "$$(rel_field "$$f" registry)/$$(rel_field "$$f" namespace)" = "$$REGISTRY_PREFIX" ]; then
		RELEASE_PREV_MANIFEST="$$f"
	fi
}

# First digest release on this host: adopt the digests of the images that are
# running NOW (recorded locally by the pull that put them here) as the rollback
# target, so even the first release can be undone by digest.
rel_baseline() {
	local tag="$$1" commit="$$2" out
	out="$$DEPLOY_STATE_DIR/releases/baseline-$$tag/manifest.json"
	mkdir -p "$$(dirname "$$out")"
	if DOCKER_CMD="$(SUDO) docker" node "$$RELEASE_TOOL" baseline --registry-prefix "$$REGISTRY_PREFIX" --tag "$$tag" \
			--release-id "baseline-$$tag" --commit "$$commit" --images "$${SHA_TAGGED_IMAGES[*]} web" --out "$$out"; then
		RELEASE_PREV_MANIFEST="$$out"
		log "No previous release manifest — adopted the digests of the running images ($$tag) as the rollback target."
	else
		warn "No previous release manifest and no recorded digests for the running images; if this deploy fails, rollback falls back to the tag '$$tag' (images already on this host)."
	fi
}

# The public APIs, through the edge, answer — beyond "the container is healthy".
rel_api_health() {
	[ -n "$$RELEASE_ACTIVE_MANIFEST" ] || return 0
	local domain svc bad=0
	domain="$$(get_deploy_env_var DOMAIN | tr -d '"')"
	[ -n "$$domain" ] || { warn "DOMAIN not set — skipping the public API health probe."; return 0; }
	log "Health: critical service APIs through https://$$domain"
	for svc in "$${RELEASE_BACKENDS[@]}"; do
		if curl $$RELEASE_IP_FLAG $$RELEASE_CURL_EXTRA -fsS --max-time 15 -o /dev/null "https://$$domain/api/$$svc/healthz"; then
			echo "  ok   /api/$$svc/healthz"
		else
			warn "  FAIL /api/$$svc/healthz"; bad=1
		fi
	done
	[ "$$bad" = "0" ]
}

# Prove the RUNNING containers are exactly the manifest's digests: each
# container's image ID must equal the ID of the image pulled by that digest.
rel_verify_running() {
	[ -n "$$RELEASE_ACTIVE_MANIFEST" ] || return 0
	local name svc digest cid want got bad=0 checked=0
	local -a cids
	while read -r name svc digest; do
		[ -n "$$svc" ] || continue
		mapfile -t cids < <(compose ps -q "$$svc" 2>/dev/null)
		if [ "$${#cids[@]}" -eq 0 ]; then warn "digest check: no running container for $$svc"; bad=1; continue; fi
		want="$$($(SUDO) docker image inspect --format '{{.Id}}' "$$REGISTRY_PREFIX/$$name@$$digest" 2>/dev/null || true)"
		if [ -z "$$want" ]; then warn "digest check: $$name@$$digest is not on this host"; bad=1; continue; fi
		for cid in "$${cids[@]}"; do
			got="$$($(SUDO) docker inspect --format '{{.Image}}' "$$cid" 2>/dev/null || true)"
			checked=$$((checked + 1))
			if [ "$$got" != "$$want" ]; then
				warn "digest check: $$svc container $${cid:0:12} runs image $$got, but release digest $$digest is $$want"; bad=1
			fi
		done
	done < <(node "$$RELEASE_TOOL" services --manifest "$$RELEASE_ACTIVE_MANIFEST" --defined "$${CORE_SERVICES[*]} nginx caddy")
	[ "$$checked" -gt 0 ] || { warn "digest check: found no running containers to compare"; return 1; }
	[ "$$bad" = "0" ] || return 1
	log "Digest check: $$checked running container(s) match release $$(rel_field "$$RELEASE_ACTIVE_MANIFEST" release_id) exactly"
}

# Drop the images of releases older than KEEP_RELEASES (never the active or the
# rollback release, never an image a kept release still uses).
rel_prune() {
	[ -n "$$RELEASE_ACTIVE_MANIFEST" ] || return 0
	local ref
	node "$$RELEASE_TOOL" prune-list --dir "$$DEPLOY_STATE_DIR/releases" --keep "$$KEEP_RELEASES" \
		--keep-ids "$$RELEASE_ID $$(basename "$$(dirname "$${RELEASE_PREV_MANIFEST:-/none/x}")")" \
		| while read -r ref; do $(SUDO) docker rmi "$$ref" >/dev/null 2>&1 || true; done
}

deploy_guard() {
	local branch dirty count
	branch="$$(git rev-parse --abbrev-ref HEAD)"
	dirty="$$(git status --porcelain)"

	if [ "$${DEPLOY_ALLOW_DIRTY:-0}" = "1" ]; then
		[ -n "$$RELEASE_MANIFEST" ] && [ -n "$$RELEASE_MANIFEST_SHA256" ] || \
			die "DEPLOY_ALLOW_DIRTY=1 is permitted only for an integrity-checked immutable release manifest."
		warn "DEPLOY_ALLOW_DIRTY=1 — branch/clean-tree guard skipped."
		warn "Deploying the reviewed immutable release manifest; local source changes are not trusted."
		return 0
	fi

	if [ "$$branch" != "Prod-Sid" ]; then
		die "Refusing to deploy: on branch '$$branch', expected 'Prod-Sid'. Switch it to Prod-Sid, or set DEPLOY_ALLOW_DIRTY=1 if you are deliberately deploying a branch by hand."
	fi

	if [ -n "$$dirty" ]; then
		count="$$(printf '%s\n' "$$dirty" | wc -l)"
		printf '%s\n' "$$dirty" | head -20 >&2
		[ "$$count" -le 20 ] || warn "… and $$((count - 20)) more"
		die "Refusing to deploy: the working tree has $$count uncommitted change(s) (above). Commit, stash, or merge it first."
	fi
}

# Last KEY=VALUE for $$1, across .env then .env.prod (same precedence compose
# gets from --env-file .env --env-file .env.prod: the later file wins). Never
# echoes the value itself — callers only use this for presence/equality
# checks, so a secret never reaches stdout/the deploy log.
get_deploy_env_var() {
	local key="$$1" val="" f line
	for f in .env .env.prod; do
		[ -f "$$f" ] || continue
		line="$$(grep -E "^$${key}=" "$$f" | tail -1 || true)"
		[ -n "$$line" ] && val="$${line#*=}"
	done
	printf '%s' "$$val"
}

# DATA_KEK_PROVIDER=dev (the historical default, same as ec9aec6 and earlier)
# is accepted here — it is not a blocker. This only rejects an unrecognized
# provider value, or an explicit DATA_KEK_PROVIDER=kms missing the Vault
# fields it needs, both of which every service's own startup validator
# (services/auth-svc/app/config.py and siblings) would also reject — just
# AFTER compose had already recreated containers. Running the same check
# here, before any image is built or container is touched, turns that into a
# fast, no-blast-radius failure instead.
deploy_env_guard() {
	local tb_env kek backend key_id vaddr vtoken

	tb_env="$$(get_deploy_env_var TB_ENV)"
	# Historical default (ec9aec6 and earlier): unset means "dev", same as every
	# service's own `data_kek_provider: str = "dev"` / `getenv(..., "dev")`.
	kek="$$(get_deploy_env_var DATA_KEK_PROVIDER)"
	kek="$${kek:-dev}"

	if [ "$$tb_env" = "production" ] && [ "$$kek" != "dev" ] && [ "$$kek" != "kms" ]; then
		die "Refusing to deploy: DATA_KEK_PROVIDER is '$$kek', neither 'dev' nor 'kms'. Every service (services/auth-svc/app/config.py and siblings) rejects this at boot. Set it to 'dev' (DevKEKProvider, the historical default) or 'kms' (with the Vault fields below) before deploying."
	fi

	[ "$$kek" = "kms" ] || return 0

	backend="$$(get_deploy_env_var DATA_KMS_BACKEND)"
	key_id="$$(get_deploy_env_var DATA_KMS_KEY_ID)"
	vaddr="$$(get_deploy_env_var VAULT_ADDR)"
	vtoken="$$(get_deploy_env_var VAULT_TOKEN)"

	[ "$$backend" = "vault-transit" ] || die "Refusing to deploy: DATA_KEK_PROVIDER=kms requires DATA_KMS_BACKEND=vault-transit — it is the only backend services/shared/crypto/crypto.py has wired (aws-kms/gcp-kms raise NotImplemented). Got '$$backend'."
	[ -n "$$key_id" ] || die "Refusing to deploy: DATA_KMS_KEY_ID is required when DATA_KEK_PROVIDER=kms."
	[ -n "$$vaddr" ]  || die "Refusing to deploy: VAULT_ADDR is required when DATA_KEK_PROVIDER=kms."
	[ -n "$$vtoken" ] || die "Refusing to deploy: VAULT_TOKEN is required when DATA_KEK_PROVIDER=kms."

	log "Probing Vault Transit key '$$key_id' at $$vaddr (token never logged or put on a command line)"
	if ! printf 'header = "X-Vault-Token: %s"\n' "$$vtoken" \
			| curl -fsS --max-time 5 -K - "$${vaddr%/}/v1/transit/keys/$$key_id" >/dev/null 2>&1; then
		die "Refusing to deploy: could not reach Vault at $$vaddr or verify transit key '$$key_id' exists and is readable with the configured VAULT_TOKEN. Fix Vault reachability/permissions, or provision the key, before deploying. Never substitute a placeholder key or token to get past this check."
	fi
	log "Vault Transit key '$$key_id' reachable — KMS KEK provider is production-ready."
}

# Global IPv4 addresses this host owns, plus DEPLOY_PUBLIC_IPS (comma list) for a
# gateway you operate that forwards its public address to this host. The value
# comes from the shell environment and/or .env/.env.prod, so a host behind a
# forwarding gateway records it once instead of on every deploy.
deploy_local_ips() {
	{ ip -4 -o addr show scope global 2>/dev/null | awk '{sub("/.*","",$$4); print $$4}'
	  printf '%s\n' "$${DEPLOY_PUBLIC_IPS:-}" | tr ',' '\n'
	  get_deploy_env_var DEPLOY_PUBLIC_IPS | tr -d '"' | tr ',' '\n'; } | grep -v '^$$' | sort -u
}

# Refuse a deploy whose PUBLIC EDGE cannot work, before any image is built or
# container touched. Every check below corresponds to a way the edge was found
# dead on 2026-11-20 while every container reported healthy: DOMAIN pointing at
# a name that does not reach this host (Caddy cannot get a certificate for it,
# and the legacy host redirects browsers to it), and a web bundle built for one
# hostname while the edge serves another.
deploy_edge_guard() {
	local domain env_domain key val host ips ip local_ips match
	domain="$$(get_deploy_env_var DOMAIN | tr -d '"')"
	[ -n "$$domain" ] || die "Refusing to deploy: DOMAIN is not set in .env or .env.prod."

	# .env.prod overrides .env (that is the compose --env-file order), so a stale
	# .env value is shadowed, not wrong — but say which one is in force.
	env_domain="$$(grep -E '^DOMAIN=' .env 2>/dev/null | tail -1 | cut -d= -f2- | tr -d '"' || true)"
	if [ -n "$$env_domain" ] && [ "$$env_domain" != "$$domain" ]; then
		warn "DOMAIN differs between files: .env has '$$env_domain', .env.prod has '$$domain'. .env.prod wins — the edge and the smoke test both use '$$domain'."
	fi

	# Every public origin the web bundle and the services emit must be the edge host.
	for key in WEB_ORIGIN INVITE_BASE_URL PUBLIC_BASE_URL VITE_AUTH_BASE VITE_TASK_BASE \
			VITE_NOTIFICATION_BASE VITE_MESSAGING_BASE VITE_INTEGRATIONS_BASE \
			VITE_TELEMETRY_BASE VITE_STICKY_BASE VITE_WS_URL; do
		val="$$(get_deploy_env_var "$$key" | tr -d '"')"
		[ -n "$$val" ] || continue
		host="$$(printf '%s' "$$val" | sed -E 's|^[A-Za-z]+://([^/:]+).*|\1|')"
		[ "$$host" = "$$domain" ] || die "Refusing to deploy: $$key points at '$$host' but DOMAIN is '$$domain'. The web bundle bakes its API/WebSocket origins in at build time, so it would load from '$$domain' and send every API call to '$$host'. Make them the same host in .env.prod."
	done

	ips="$$(getent ahostsv4 "$$domain" 2>/dev/null | awk '{print $$1}' | sort -u | tr '\n' ' ')"
	[ -n "$$ips" ] || die "Refusing to deploy: DOMAIN '$$domain' does not resolve in DNS from this host."
	local_ips="$$(deploy_local_ips | tr '\n' ' ')"
	match=0
	for ip in $$ips; do
		case " $$local_ips " in *" $$ip "*) match=1 ;; esac
	done
	[ "$$match" = "1" ] || die "Refusing to deploy: DOMAIN '$$domain' resolves to $$ips— not this host ($$local_ips). Caddy cannot obtain a certificate for a name that does not reach it, and every request to the name lands on some other machine. Point the DNS record at this host, or, if a gateway you operate forwards that address here, set DEPLOY_PUBLIC_IPS=<that address> and confirm the forward passes :80 and :443 through."
	log "Edge guard: DOMAIN '$$domain' resolves to this host; all public origins match."
}

# Validate the EXACT Caddyfile and env the edge will load, using the candidate
# image, before production is touched. `docker run` (not `compose run`) on
# purpose: no network and no volumes, so validating can never touch the live
# certificate store. Catches an ambiguous or malformed site definition here,
# not as a crash-looping edge after caddy has been recreated.
deploy_caddy_validate() {
	local out domain caddy_file
	domain="$$(get_deploy_env_var DOMAIN | tr -d '"')"
	# Validate the file docker-compose.prod.yml actually MOUNTS (today Caddyfile.internal),
	# not a hard-coded sibling: the .waf file is only the rollback artifact, so validating it
	# let a broken mounted file reach `--force-recreate caddy` (crash-looping edge).
	caddy_file="$$(sed -nE 's|^[[:space:]]*-[[:space:]]+\./(infra/caddy/Caddyfile[A-Za-z0-9._-]*):/etc/caddy/Caddyfile:ro.*|\1|p' docker-compose.prod.yml | head -1)"
	[ -n "$$caddy_file" ] && [ -f "$$caddy_file" ] || caddy_file="infra/caddy/Caddyfile.waf"
	local caddy_image
	caddy_image="$$(deploy_image_ref caddy-waf)"
	log "Validating $$caddy_file for DOMAIN '$$domain' with $$caddy_image"
	if ! out="$$($(SUDO) docker run --rm --network none \
			-e DOMAIN="$$domain" -e ACME_EMAIL="$$(get_deploy_env_var ACME_EMAIL | tr -d '"')" \
			--add-host host.docker.internal:host-gateway \
			-v "$$PWD/$$caddy_file:/etc/caddy/Caddyfile:ro" \
			-v "$$PWD/infra/caddy/coraza:/etc/caddy/coraza:ro" \
			"$$caddy_image" \
			caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile 2>&1)"; then
		printf '%s\n' "$$out" | tail -15 >&2
		die "Refusing to deploy: Caddy rejects $$caddy_file for DOMAIN '$$domain' (above). No production service was changed."
	fi
}

deploy_fetch() {
	log "Fetching origin"
	git fetch --prune origin
	local branch
	branch="$$(git rev-parse --abbrev-ref HEAD)"
	if ! git merge --ff-only "origin/$$branch"; then
		if [ "$${DEPLOY_ALLOW_DIRTY:-0}" = "1" ]; then
			warn "Fast-forward skipped (DEPLOY_ALLOW_DIRTY=1); deploying the current tree."
		else
			die "Cannot fast-forward to origin/$$branch — the host has diverged. Resolve by hand."
		fi
	fi
}

deploy_build_or_pull_images() {
	if [ "$$PRELOADED" = "1" ]; then
		release_verify_local_images "$$IMAGE_TAG"
	elif [ "$$PULL_MODE" = "1" ]; then
		log "Pulling images from $$REGISTRY_PREFIX (tag $$IMAGE_TAG)"
		# Only the images this project publishes — nginx because in pull mode
		# it IS the web bundle image (see compose() above / the `nginx` service).
		compose pull "$${BUILT_SERVICES[@]}" nginx
	else
		log "Building service images"
		local legacy=() s
		for s in "$${BUILT_SERVICES[@]}"; do
			rust_in_active "$$s" || legacy+=("$$s")
		done
		compose build "$${legacy[@]}"
		# External mail: fetch the ClamAV image NOW, before anything in production
		# is touched (a pull failure inside the rollout would trigger a full rollback).
		# It has a 300 s first-boot signature download, so it is started with the
		# core services but deliberately NOT in any health gate (60 s cap).
		if compose config --services 2>/dev/null | grep -qx clamav; then
			compose pull clamav || die "cannot pull the ClamAV image (clamav/clamav:stable); nothing in production was changed."
		fi
		# Rust-first: a Rust image that will not build costs only that service its
		# Rust build. This is still BEFORE the first production mutation, so
		# nothing running has been touched yet.
		for s in "$${RUST_ACTIVE[@]}"; do
			log "Building $$s (Rust)"
			if ! compose build "$$s"; then
				warn "Rust build of $$s FAILED - falling back to the Go/Python image for this service."
				rust_drop "$$s"
				compose build "$$s"
			fi
		done
		if [ "$${#RUST_ACTIVE[@]}" -gt 0 ]; then
			log "Rust-first services this deploy: $${RUST_ACTIVE[*]}"
		else
			log "No Rust services this deploy - everything runs the Go/Python images."
		fi
	fi
}

# Any `${VAR:?...}` in docker-compose.prod.yml fails interpolation for the
# WHOLE file — even a service nobody is `up`-ing this run (compose parses the
# full YAML before filtering to the requested services) — so a single blank
# required var breaks every compose invocation, not just the one that needs
# it. GRAFANA_ADMIN_PASSWORD is the one var in that set with no safe default
# but also no human decision behind it (unlike DOMAIN/ACME_EMAIL/TURN_SECRET,
# which name real external state) — so, and only for this one, generate it
# instead of dying. Idempotent and non-destructive: an existing non-empty
# value, in .env OR .env.prod, is never touched or rotated.
deploy_ensure_grafana_password() {
	[ -n "$$(get_deploy_env_var GRAFANA_ADMIN_PASSWORD)" ] && return 0
	[ -f .env.prod ] || die "GRAFANA_ADMIN_PASSWORD is unset and .env.prod does not exist to generate one into; create it from .env.prod.example first."
	local pw
	pw="$$(openssl rand -hex 24)"
	[ -n "$$pw" ] || die "Failed to generate GRAFANA_ADMIN_PASSWORD (openssl rand produced no output)."
	# Append, never truncate/rewrite — .env.prod carries other live secrets.
	# umask here only guards the window before the explicit chmod below.
	(umask 077; printf '\n# Auto-generated by make prod-deploy (%s) — never overwritten once set; rotate by editing this line yourself.\nGRAFANA_ADMIN_PASSWORD=%s\n' "$$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$$pw" >> .env.prod)
	chmod 600 .env.prod
	log "GRAFANA_ADMIN_PASSWORD was missing — generated a new one and appended it to .env.prod (value never logged)."
}

deploy_preflight() {
	local file key_metadata
	# deploy_env_guard was added by 0747291e specifically to catch the 2026-10-30
	# incident class before any container is touched, but it was never called
	# from here (or anywhere) — so the guard existed in the tree and still let
	# that deploy reach compose, crash-loop both auth-svc replicas, and trigger
	# the automatic rollback. Call it first so a missing/incomplete KMS config
	# fails fast, before TLS/key checks or any image is built.
	deploy_env_guard
	deploy_edge_guard
	deploy_ensure_grafana_password
	for file in infra/postgres/certs/server.crt infra/postgres/certs/server.key infra/postgres/certs/ca.crt; do
		[ -s "$$file" ] || die "PostgreSQL TLS material is missing or empty: $$file. Restore the existing trusted production certificates before deploying; do not generate a replacement CA without updating clients."
	done
	for file in keys/ed25519_private.pem keys/ed25519_public.pem; do
		[ -s "$$file" ] || die "JWT signing key material is missing or empty: $$file. Restore the existing production keypair before deploying; do not generate a replacement keypair."
	done
	key_metadata="$$(stat -c '%a:%u' keys/ed25519_private.pem 2>/dev/null)" || \
		die "Cannot verify keys/ed25519_private.pem permissions; expected mode 600 and uid 10001."
	[ "$$key_metadata" = "600:10001" ] || \
		die "Unsafe keys/ed25519_private.pem ownership or mode ($$key_metadata); expected mode 600 and uid 10001."
	key_metadata="$$(stat -c '%a:%u' infra/postgres/certs/server.key 2>/dev/null)" || \
		die "Cannot verify infra/postgres/certs/server.key permissions; expected mode 600 and uid 70."
	[ "$$key_metadata" = "600:70" ] || \
		die "Unsafe infra/postgres/certs/server.key ownership or mode ($$key_metadata); expected mode 600 and uid 70."
}

deploy_tag_latest() {
	[ "$$PULL_MODE" != "1" ] || return 0
	local img repo
	for img in "$${SHA_TAGGED_IMAGES[@]}"; do
		# A Rust-first service has no legacy image at this tag (it was never built);
		# its running image is <svc>-rust.
		repo="$$img"
		rust_in_active "$$img" && repo="$$img-rust"
		$(SUDO) docker tag "$$REGISTRY_PREFIX/$$repo:$$IMAGE_TAG" "$$REGISTRY_PREFIX/$$repo:latest"
	done
}

deploy_core() {
	log "Rolling core services (each service runs its migrations at boot)"
	if [ "$${#RUST_ACTIVE[@]}" -eq 0 ]; then
		compose up -d --remove-orphans "$${CORE_SERVICES[@]}"
		return 0
	fi
	# Everything that is NOT Rust-first rolls exactly as before. The Rust services
	# are then rolled one at a time (--no-deps, so a failing Rust service cannot
	# fail `up` for its dependents), each with its own health gate and fallback.
	local legacy=() s
	for s in "$${CORE_SERVICES[@]}"; do
		rust_in_active "$$s" || legacy+=("$$s")
	done
	compose up -d --remove-orphans "$${legacy[@]}"
	deploy_rust_rollout
}

# One Rust service at a time, in RUST_SERVICES order (sticky-svc before
# sticky-relay, which depends on it). A service that does not become healthy
# falls back to its Go/Python image; a legacy image that ALSO fails is a real
# failure and is left to the ERR trap's full rollback.
deploy_rust_rollout() {
	local s
	for s in "$${RUST_ACTIVE[@]}"; do
		log "Rolling $$s (Rust)"
		rust_drain "$$s" "legacy"
		if compose up -d --no-deps "$$s" && deploy_wait_healthy "$$s"; then
			continue
		fi
		warn "Rust $$s is not healthy - last log lines:"
		compose logs --no-color --tail 40 "$$s" >&2 || true
		warn "FALLING BACK to the Go/Python image for $$s (the other services are unaffected)."
		rust_drop "$$s"
		rust_drain "$$s" "Rust"
		compose build "$$s"
		compose up -d --no-deps "$$s"
		deploy_wait_healthy "$$s"
	done
}

deploy_web_build() {
	if [ "$$PULL_MODE" = "1" ]; then
		log "Web bundle ships inside the nginx image — nothing to build"
		return 0
	fi
	log "Building web bundle before changing production services"
	compose run --rm --no-deps web-builder sh -lc \
		"npm ci --ignore-scripts && npx --no-install patch-package && npm run build -w @taskboard/web"
}

deploy_web_publish() {
	if [ "$$PULL_MODE" != "1" ]; then
		log "Publishing verified web bundle"
		# Never `rm -rf /dist/*` first: that leaves nginx serving nothing (or a
		# half-copied bundle) for the whole copy. Order instead: refuse an
		# incomplete build; add the new files beside the live ones (content-hashed
		# asset names cannot overwrite them); swap index.html LAST, by rename, so
		# a reader sees the old complete shell or the new complete shell, never a
		# shell whose assets are missing; only then drop what the build no longer ships.
		compose run --rm --no-deps -T web-builder sh -lc '
			set -eu
			src=apps/web/dist; dst=/dist
			[ -s "$$src/index.html" ] || { echo "publish: the build produced no index.html" >&2; exit 1; }
			for a in $$(grep -o "/assets/[^\"]*" "$$src/index.html"); do
				[ -f "$$src$$a" ] || { echo "publish: index.html references $$a, which the build did not produce" >&2; exit 1; }
			done
			(cd "$$src" && find . -type f ! -path ./index.html) | while read -r f; do
				mkdir -p "$$dst/$$(dirname "$$f")"; cp -p "$$src/$$f" "$$dst/$$f"
			done
			cp -p "$$src/index.html" "$$dst/.index.html.new" && mv -f "$$dst/.index.html.new" "$$dst/index.html"
			(cd "$$dst" && find . -type f | sed "s|^\./||" | sort) > /tmp/live.list
			(cd "$$src" && find . -type f | sed "s|^\./||" | sort) > /tmp/new.list
			comm -23 /tmp/live.list /tmp/new.list | while read -r f; do rm -f "$$dst/$$f"; done
		'
	fi
	log "Recreating nginx without re-running its web-builder dependency"
	compose up -d --no-deps --force-recreate nginx
	deploy_verify_nginx_bundle
}

# Healthy is not the same as serving the app: /healthz answers with an empty
# docroot. Ask the RUNNING nginx for the shell, and for every asset it names.
deploy_verify_nginx_bundle() {
	log "Verifying nginx serves a complete bundle"
	compose exec -T nginx sh -c '
		set -eu
		root=/usr/share/nginx/html
		[ -s "$$root/index.html" ] || { echo "nginx: no index.html in $$root" >&2; exit 1; }
		for a in $$(grep -o "/assets/[^\"]*" "$$root/index.html"); do
			[ -f "$$root$$a" ] || { echo "nginx: index.html references $$a, which is not in the docroot" >&2; exit 1; }
		done
		for p in / /app /index.html; do
			wget -q -O /dev/null "http://127.0.0.1:8080$$p" || { echo "nginx: GET $$p failed" >&2; exit 1; }
		done'
}

deploy_web_bundle() {
	deploy_web_build
	deploy_web_publish
}

deploy_caddy() {
	log "Recreating Caddy after nginx and core services are ready"
	compose up -d --no-deps --force-recreate caddy
}

# Per-container "is this a lost cause" probe. Prints a one-line reason and
# returns 0 when the container is in a fatal restart loop / has crashed, so the
# health gate can fail NOW instead of burning the rest of its timeout. The
# fields are only readable from a real `docker inspect`; anything unparseable
# is treated as "not provably fatal" and left to the normal timeout.
container_fatal_reason() {
	local cid="$$1" info status restarting restarts exitcode oom
	info="$$($(SUDO) docker inspect \
		--format '{{.State.Status}}|{{.State.Restarting}}|{{.RestartCount}}|{{.State.ExitCode}}|{{.State.OOMKilled}}' \
		"$$cid" 2>/dev/null || true)"
	IFS='|' read -r status restarting restarts exitcode oom <<<"$$info"
	[[ "$${restarts:-}" =~ ^[0-9]+$$ ]] || return 1
	if [ "$$oom" = "true" ]; then
		printf 'OOM-killed (restarts=%s)' "$$restarts"; return 0
	fi
	if [ "$$restarting" = "true" ] || [ "$$status" = "restarting" ]; then
		if [ "$$restarts" -ge 2 ]; then
			printf 'restart loop (restarts=%s, last exit=%s)' "$$restarts" "$$exitcode"; return 0
		fi
	fi
	if [ "$$status" = "exited" ] && [ "$$exitcode" != "0" ]; then
		printf 'exited with code %s (restarts=%s)' "$$exitcode" "$$restarts"; return 0
	fi
	if [ "$$restarts" -ge 3 ]; then
		printf 'restarted %s times, last exit=%s' "$$restarts" "$$exitcode"; return 0
	fi
	return 1
}

# Failure report for the health gate: for every service that is not healthy,
# its container status, health-check output and recent logs, then a "likely
# cause" line when the logs identify the real startup failure.
deploy_health_diagnostics() {
	local svc cid logs cause="" db_hint=0
	local -a cids
	for svc in "$$@"; do
		printf -- '--- %s ---\n' "$$svc" >&2
		mapfile -t cids < <(compose ps -q "$$svc" 2>/dev/null)
		for cid in "$${cids[@]}"; do
			$(SUDO) docker inspect --format \
				'container {{.Name}}: status={{.State.Status}} health={{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}} restarts={{.RestartCount}} exit={{.State.ExitCode}} oom={{.State.OOMKilled}}' \
				"$$cid" >&2 2>&1 || true
			$(SUDO) docker inspect --format \
				'{{if .State.Health}}{{range .State.Health.Log}}  healthcheck exit={{.ExitCode}}: {{.Output}}{{"\n"}}{{end}}{{end}}' \
				"$$cid" 2>/dev/null | tail -n 4 >&2 || true
		done
		logs="$$(compose logs --tail 40 "$$svc" 2>&1 || true)"
		printf '%s\n' "$$logs" >&2
		if printf '%s' "$$logs" | grep -qiE 'InvalidPasswordError|password authentication failed'; then
			cause="$$cause$$svc: PostgreSQL rejected its login (role missing or password mismatch). Provisioning: scripts/create-<service>-db.sh / scripts/preflight-db-roles.sh. "
			db_hint=1
		elif printf '%s' "$$logs" | grep -qiE 'database ".*" does not exist|InvalidCatalogNameError'; then
			cause="$$cause$$svc: its database does not exist (run the matching scripts/create-*-db.sh). "
			db_hint=1
		elif printf '%s' "$$logs" | grep -qE 'Application startup failed|Traceback'; then
			cause="$$cause$$svc: application startup failed (see its log above). "
		fi
	done
	if [ "$$db_hint" = "1" ]; then
		printf -- '--- postgres (auth failures) ---\n' >&2
		compose logs --tail 300 postgres 2>&1 | grep -E 'FATAL' | tail -n 6 >&2 || true
	fi
	[ -z "$$cause" ] || warn "Likely cause: $$cause"
}

deploy_wait_healthy() {
	local timeout="$$HEALTH_TIMEOUT"
	if ! [[ "$$timeout" =~ ^[0-9]+$$ ]] || [ "$$timeout" -gt "$$HEALTH_TIMEOUT_MAX" ]; then
		warn "HEALTH_TIMEOUT='$$timeout' is not within 0-$${HEALTH_TIMEOUT_MAX}; using $${HEALTH_TIMEOUT_MAX}s."
		timeout="$$HEALTH_TIMEOUT_MAX"
	fi
	local deadline=$$((SECONDS + timeout))
	local svc cid status reason
	local -a cids pending failing_svcs fatal services=("$${@}")
	[ "$${#services[@]}" -gt 0 ] || services=("$${HEALTH_SERVICES[@]}")

	while :; do
		pending=()
		fatal=()
		failing_svcs=()
		for svc in "$${services[@]}"; do
			# `ps -q` prints one container ID per line for a replicated
			# service (auth-svc, task-svc, etc. run 2 replicas) — inspect
			# each separately rather than joining them into one `docker
			# inspect` call, which can't report a multi-line status cleanly.
			mapfile -t cids < <(compose ps -q "$$svc" 2>/dev/null)
			if [ "$${#cids[@]}" -eq 0 ]; then
				pending+=("$$svc(missing)")
				failing_svcs+=("$$svc")
				continue
			fi
			for cid in "$${cids[@]}"; do
				status="$$($(SUDO) docker inspect \
					--format '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' \
					"$$cid" 2>/dev/null || echo unknown)"
				if [ "$$status" != "healthy" ]; then
					pending+=("$$svc($$status)")
					failing_svcs+=("$$svc")
					if reason="$$(container_fatal_reason "$$cid")"; then
						fatal+=("$$svc[$${cid:0:12}]: $$reason")
					fi
				fi
			done
		done

		[ "$${#pending[@]}" -eq 0 ] && return 0

		if [ "$${#fatal[@]}" -gt 0 ]; then
			warn "fatal startup failure (not waiting for the $${timeout}s timeout): $${fatal[*]}"
			mapfile -t failing_svcs < <(printf '%s\n' "$${failing_svcs[@]}" | sort -u)
			deploy_health_diagnostics "$${failing_svcs[@]}"
			return 1
		fi
		if [ "$$SECONDS" -ge "$$deadline" ]; then
			warn "not healthy after $${timeout}s: $${pending[*]}"
			mapfile -t failing_svcs < <(printf '%s\n' "$${failing_svcs[@]}" | sort -u)
			deploy_health_diagnostics "$${failing_svcs[@]}"
			return 1
		fi
		sleep 5
	done
}

# Verify every database role this deploy depends on BEFORE any service is
# rolled. Postgres's image entrypoint only runs infra/postgres/init/* on an
# EMPTY data volume, so on an existing volume a service added later finds no
# role and crash-loops with an auth error indistinguishable from a bad password;
# scripts/preflight-db-roles.sh turns that into a clear pre-deploy failure.
# billing-svc is decommissioned, so this no longer runs scripts/create-billing-db.sh
# and no longer requires billingdb/billing_user: the database is KEPT on existing
# hosts (historical rows, restore point) but nothing deployed here depends on it.
# It runs inside the armed rollback trap (the `compose up -d postgres` is a
# production mutation) but before any application service is rolled; a failure
# here leaves the running services untouched.
deploy_provision_db() {
	log "Checking per-service database roles (read-only; existing data untouched)"
	compose up -d postgres
	deploy_wait_healthy postgres
	$(SUDO) env COMPOSE_FILE=docker-compose.prod.yml COMPOSE_ENV_FILES=.env,.env.prod \
		bash scripts/preflight-db-roles.sh \
		|| { warn "A required database or role is still missing (output above); no application service has been rolled."; return 1; }
}

deploy_smoke_test() {
	# The EFFECTIVE domain (.env.prod over .env — what compose gave Caddy), not a
	# raw read of .env: the two disagreed on 2026-11-20 and the smoke test
	# checked a host the edge only redirected away from.
	local domain
	domain="$$(get_deploy_env_var DOMAIN | tr -d '"')"
	if [ -z "$$domain" ]; then
		warn "DOMAIN not set in .env or .env.prod — skipping the HTTPS smoke test."
		return 0
	fi
	# Layer by layer, naming the one that broke: DNS -> TCP -> TLS -> HTTP -> redirect.
	log "Smoke test: edge reachability of https://$$domain"
	node scripts/smoke-edge.mjs "https://$$domain" --expect-ip "$$(deploy_local_ips | paste -sd, -)"

	# A 200 status cannot tell you the app WORKS — smoke-web.mjs checks the shell,
	# every asset, that the bundle calls this same host, and boots it in a real
	# browser where one exists (and says INCOMPLETE where none does).
	log "Smoke test: does the app boot?"
	node scripts/smoke-web.mjs "https://$$domain"
}

deploy_failure() {
	local failure_status="$$1"
	trap - ERR
	warn "Deployment failed with exit status $$failure_status. Production Compose services, images, and statuses before recovery:"
	compose ps -a >&2 || warn "Could not obtain the production Compose status; inspect the project manually before recovery."
	if [ -n "$$prev_tag" ]; then
		# Machine-readable outcome for the Jenkins pipeline. set -e aborts the
		# function on the first failing rollback step, and the EXIT trap then
		# reports FAILED; reaching the next line means the rollback verified.
		trap 'echo "BLISSWORK_ROLLBACK_RESULT=FAILED" >&2' EXIT
		deploy_rollback "$$prev_tag_sha" "$$prev_tag" "$$started_dirty"
		trap - EXIT
		echo "BLISSWORK_ROLLBACK_RESULT=SUCCESS" >&2
	else
		warn "Deployment failed with no known-good release; automatic rollback is unavailable. Production may be partially updated. Follow the documented first-release recovery procedure."
	fi
	exit 1
}

# $1 = previous known-good commit to reset to; EMPTY skips the reset. Used by
#      prod-deploy's automatic failure path and standalone `make prod-rollback`
#      (empty — manual rollback does not rewrite git state).
# $2 = prev_tag to redeploy. Required.
# $3 = "1" when this deploy STARTED on a dirty working tree or under
#      DEPLOY_ALLOW_DIRTY=1. `git reset --hard` would then destroy the
#      operator's uncommitted work, so `git reset --keep` is used instead: it
#      moves HEAD back and refuses (leaving everything untouched) rather than
#      overwrite a local change.
deploy_rollback() {
	local prev_release_sha="$$1" prev_tag="$$2" started_dirty="$${3:-0}"
	local web_source_matches=1 rollback_sha rollback_incomplete=0
	[ -n "$$prev_tag" ] || die "rollback: no previous known-good tag recorded ($$DEPLOY_LAST_GOOD is empty or missing)."
	warn "Rolling back to $${prev_release_sha:-the current checkout} (images: $$prev_tag)"

	# The local web bundle is built from this checkout, not from the image tag.
	# Never rebuild it unless the source is known to match the image being restored.
	if [ -z "$$prev_release_sha" ] && [ "$$PULL_MODE" != "1" ]; then
		rollback_sha="$$(git rev-parse "$$prev_tag^{commit}" 2>/dev/null || true)"
		[ -n "$$rollback_sha" ] && [ "$$rollback_sha" = "$$(git rev-parse HEAD)" ] || \
			die "rollback: check out the source commit for image tag $$prev_tag before rolling back the web bundle."
		[ -z "$$(git status --porcelain)" ] || \
			die "rollback: the source tree is dirty; make it clean before rebuilding the rollback web bundle."
	fi

	if [ "$$PULL_MODE" != "1" ] && [ "$$started_dirty" = "1" ]; then
		web_source_matches=0
	fi
	if [ -z "$$prev_release_sha" ]; then
		:
	elif [ "$$started_dirty" != "1" ]; then
		git reset --hard "$$prev_release_sha"
	elif ! git reset --keep "$$prev_release_sha"; then
		if [ "$$PULL_MODE" != "1" ]; then web_source_matches=0; fi
		warn "Deploy started on a dirty tree (or DEPLOY_ALLOW_DIRTY=1), so the working tree was NOT hard-reset and your uncommitted changes are intact."
		warn "git could not move HEAD back to $$prev_release_sha without touching them; HEAD is still at $$(git rev-parse HEAD). Move it yourself when ready: git reset --keep $$prev_release_sha"
	fi

	# CORE_SERVICES/BUILT_SERVICES/CORE_HEALTH_SERVICES were expanded by Make
	# from the Makefile checked out when `make prod-deploy` STARTED, which can
	# be newer than the commit we just reset to above (e.g. it added a
	# service the rollback target's compose files don't define yet). Reseat
	# every service list against what the now-checked-out compose config
	# actually defines, or `compose up` dies with "no such service: X".
	# Release deploys: the candidate's digest override must not be consulted
	# while we measure what the rolled-back checkout defines.
	local rollback_by_digest=0
	if [ -z "$$RELEASE_PREV_MANIFEST" ]; then rel_resolve_prev "$$prev_tag"; fi
	RELEASE_COMPOSE_FILE=""; rust_apply_args
	local defined_services
	defined_services="$$(compose config --services 2>/dev/null)"
	if [ -n "$$defined_services" ]; then
		CORE_SERVICES=($$(comm -12 <(printf '%s\n' "$${CORE_SERVICES[@]}" | sort) <(printf '%s\n' "$$defined_services" | sort)))
		BUILT_SERVICES=($$(comm -12 <(printf '%s\n' "$${BUILT_SERVICES[@]}" | sort) <(printf '%s\n' "$$defined_services" | sort)))
		CORE_HEALTH_SERVICES=($$(comm -12 <(printf '%s\n' "$${CORE_HEALTH_SERVICES[@]}" | sort) <(printf '%s\n' "$$defined_services" | sort)))
	fi

	# Rust-first: put back exactly what the PREVIOUS good deploy was running --
	# its Rust services where their <svc>-rust:<prev_tag> image is still on this
	# host and its override file exists at that commit, Go/Python for the rest.
	# A first Rust deploy has no state file, so its rollback is all Go/Python.
	local s repo missing=() svc images_available=1 img
	RUST_ACTIVE=()
	if [ "$$PULL_MODE" != "1" ]; then
		for s in $$(rust_read_list "$$RUST_STATE_FILE"); do
			if [ -f "docker-compose.rust.d/$$s.yml" ] && $(SUDO) docker image inspect "$$REGISTRY_PREFIX/$$s-rust:$$prev_tag" >/dev/null 2>&1; then
				RUST_ACTIVE+=("$$s")
			fi
		done
	fi
	rust_apply_args
	# Rollback must stop any currently running implementation before Compose starts
	# the restored one. This also handles a rollback to an all-legacy fleet.
	for s in $(RUST_DRAIN_SERVICES); do
		compose stop "$$s" || warn "could not stop $$s before rollback; continuing (mixed fleet remains possible)"
	done
	# Restore by DIGEST when the previous release is known: no tag lookup, no
	# build — the exact image set that was verified healthy last time.
	if [ -n "$$RELEASE_PREV_MANIFEST" ] && [ -f "$$RELEASE_PREV_MANIFEST" ]; then
		RELEASE_ACTIVE_MANIFEST="$$RELEASE_PREV_MANIFEST"
		rel_gen_override "$$RELEASE_PREV_MANIFEST" "$$(dirname "$$RELEASE_PREV_MANIFEST")/docker-compose.release.yml"
		rollback_by_digest=1
		warn "Rolling back by digest to release $$(rel_field "$$RELEASE_PREV_MANIFEST" release_id) (no rebuild, no tags)."
	else
		RELEASE_ACTIVE_MANIFEST=""
		if rel_mode; then warn "No previous release manifest: rollback falls back to the tag '$$prev_tag' (images already on this host)."; fi
	fi
	for img in "$${SHA_TAGGED_IMAGES[@]}"; do
		repo="$$img"
		rust_in_active "$$img" && repo="$$img-rust"
		if ! $(SUDO) docker image inspect "$$REGISTRY_PREFIX/$$repo:$$prev_tag" >/dev/null 2>&1; then
			images_available=0
			svc="$$img"
			[ "$$img" != "caddy-waf" ] || svc="caddy"
			missing+=("$$svc")
		fi
	done
	if [ "$$rollback_by_digest" = "1" ]; then
		export IMAGE_TAG="$$prev_tag"
		compose pull "$${BUILT_SERVICES[@]}" nginx
		compose up -d --remove-orphans "$${CORE_SERVICES[@]}"
	elif [ "$$images_available" = "1" ]; then
		# Restore the complete known-good image set from the local store.
		export IMAGE_TAG="$$prev_tag"
		compose up -d --remove-orphans "$${CORE_SERVICES[@]}"
	elif [ "$$PULL_MODE" = "1" ]; then
		warn "No local image set tagged '$$prev_tag' — pulling it from $$REGISTRY_PREFIX."
		export IMAGE_TAG="$$prev_tag"
		compose pull "$${BUILT_SERVICES[@]}" nginx
		compose up -d --remove-orphans "$${CORE_SERVICES[@]}"
	else
		warn "No complete local image set tagged '$$prev_tag' — rebuilding the missing ones ($${missing[*]}) from it."
		export IMAGE_TAG="$$prev_tag"
		compose build "$${missing[@]}"
		compose up -d --remove-orphans "$${CORE_SERVICES[@]}"
	fi
	deploy_wait_healthy "$${CORE_HEALTH_SERVICES[@]}"
	if [ "$$web_source_matches" = "1" ]; then
		deploy_web_bundle
	else
		warn "Rollback incomplete: skipped web bundle rebuild because this checkout may not match rollback image $$prev_tag. Check out the matching source and rebuild the web bundle before considering rollback complete."
		rollback_incomplete=1
	fi
	deploy_caddy
	deploy_wait_healthy
	deploy_smoke_test
	if [ "$$rollback_by_digest" = "1" ]; then
		rel_api_health
		rel_verify_running
	fi
	export IMAGE_TAG="$$prev_tag"
	deploy_tag_latest
	if [ "$$rollback_incomplete" = "1" ]; then
		return 1
	fi

	rust_write_list "$$RUST_STATE_FILE" "$${RUST_ACTIVE[*]}"
	warn "Rollback complete: production is back on $$prev_tag (Rust services: $${RUST_ACTIVE[*]:-none})."
}

# Image retention: per service keep the CURRENT image and at most ONE previous
# image (KEEP_IMAGE_TAGS = 2 in total), so per-deploy tags can't fill the disk.
# `latest` is never a candidate (always points at the live set). Protected tags
# are always kept and are counted against the window FIRST: the tag being
# deployed ($$IMAGE_TAG), the live last-good tag, and the previous last-good tag
# ($$PREV_GOOD_TAG, the rollback target). Only the remaining slots go to the
# newest other tags, so a failed deploy's leftover tag can never push the real
# rollback image out of the window, and the window is never exceeded.
deploy_prune_old_images() {
	local img tag s lastgood protect kept keep_n="$$KEEP_IMAGE_TAGS"
	local -a repos=("$${SHA_TAGGED_IMAGES[@]}") tags
	lastgood="$$(cat "$$DEPLOY_LAST_GOOD" 2>/dev/null || true)"
	protect=" $${IMAGE_TAG:-} $$lastgood $${PREV_GOOD_TAG:-} "
	for s in "$${RUST_ACTIVE[@]}"; do repos+=("$$s-rust"); done
	for img in "$${repos[@]}"; do
		tags=()
		while IFS= read -r tag; do tags+=("$$tag"); done < <($(SUDO) docker images "$$REGISTRY_PREFIX/$$img" --format '{{.Tag}}|{{.CreatedAt}}' 2>/dev/null \
			| grep -v '^latest|' | grep -v '^<none>|' | sort -t'|' -k2 -r | cut -d'|' -f1 || true)
		kept=0
		for tag in "$${tags[@]}"; do
			[ -n "$$tag" ] || continue
			case "$$protect" in *" $$tag "*) kept=$$((kept + 1));; esac
		done
		for tag in "$${tags[@]}"; do
			[ -n "$$tag" ] || continue
			case "$$protect" in *" $$tag "*) continue;; esac
			if [ "$$kept" -lt "$$keep_n" ]; then kept=$$((kept + 1)); continue; fi
			$(SUDO) docker rmi "$$REGISTRY_PREFIX/$$img:$$tag" >/dev/null 2>&1 || true
		done
	done
}

# The full pipeline: guard → lock → verify rollback target → fetch → build/
# pull → web preflight → core → core health → publish web/roll edges → full
# health → smoke → promote aliases and last-good → prune. Anything failing
# after the trap is armed rolls back to the complete previously verified set.
deploy_run() {
	mkdir -p "$$DEPLOY_STATE_DIR"
	local prev_tag prev_tag_sha new_sha candidate_sha started_dirty
	prev_tag="$$(cat "$$DEPLOY_LAST_GOOD" 2>/dev/null || true)"
	log "Current checkout: $$(git rev-parse HEAD) (images: $${prev_tag:-unknown})"
	if [ -z "$$prev_tag" ] && [ "$${DEPLOY_ALLOW_NO_ROLLBACK:-0}" != "1" ]; then
		die "No known-good release in $$DEPLOY_LAST_GOOD. No production services were changed. Verify the running image set and establish an approved recovery target, or use the documented first-release procedure."
	fi
	if [ -n "$$prev_tag" ]; then
		prev_tag_sha="$$(git rev-parse "$$prev_tag^{commit}" 2>/dev/null || true)"
		[ -n "$$prev_tag_sha" ] || die "Known-good image tag '$$prev_tag' does not resolve to a Git commit; verify and reconcile the rollback source before deployment."
	fi
	if [ -z "$$prev_tag" ]; then
		warn "DEPLOY_ALLOW_NO_ROLLBACK=1 — this rollout has no automatic rollback target; a failure requires the documented manual recovery procedure."
	fi
	# Decided before fetching: a failed deploy must not hard-reset uncommitted
	# work when restoring the source commit for the known-good image tag.
	started_dirty=0
	if [ "$${DEPLOY_ALLOW_DIRTY:-0}" = "1" ] || [ -n "$$(git status --porcelain)" ]; then
		started_dirty=1
	fi

	deploy_fetch

	new_sha="$$(git rev-parse HEAD)"
	IMAGE_TAG="$${REQUESTED_TAG:-$$(git rev-parse --short HEAD)}"
	export IMAGE_TAG
	if [ -n "$${REQUESTED_TAG:-}" ]; then
		log "Deploying $$new_sha with caller-supplied image tag '$$IMAGE_TAG'"
	else
		log "Deploying $$new_sha as image tag '$$IMAGE_TAG'"
	fi
	[ "$$IMAGE_TAG" != "latest" ] || die "prod-deploy requires an immutable image tag, not 'latest'."
	candidate_sha="$$(git rev-parse "$$IMAGE_TAG^{commit}" 2>/dev/null || true)"
	[ "$$candidate_sha" = "$$new_sha" ] || die "Candidate image tag '$$IMAGE_TAG' must resolve to deployed commit $$new_sha."
	if [ -n "$$prev_tag" ] && [ "$$IMAGE_TAG" = "$$prev_tag" ]; then
		die "Candidate tag '$$IMAGE_TAG' is the current known-good tag; refusing to overwrite the rollback image. Use a new immutable tag."
	fi

	deploy_env_guard
	deploy_preflight
	if rel_mode; then
		# Decide the rollback target (previous manifest, or the digests of what
		# runs now) and switch compose to the candidate's digests BEFORE anything
		# is pulled or touched.
		rel_init_tool
		rel_resolve_prev "$$prev_tag"
		if [ -z "$$RELEASE_PREV_MANIFEST" ] && [ -n "$$prev_tag" ]; then
			rel_baseline "$$prev_tag" "$$prev_tag_sha"
		fi
		rel_prepare
	fi
	deploy_build_or_pull_images
	deploy_caddy_validate
	deploy_web_build

	# Image pulls/builds and the web preflight have not changed production
	# services. Arm rollback only once the first production mutation is next.
	# `trap - ERR` first thing INSIDE the handler prevents recursive rollback.
	trap 'deploy_failure "$$?"' ERR

	deploy_provision_db
	deploy_core

	log "Waiting for core healthchecks (timeout $${HEALTH_TIMEOUT}s)"
	deploy_wait_healthy "$${CORE_HEALTH_SERVICES[@]}"
	deploy_web_publish
	deploy_wait_healthy nginx
	deploy_caddy
	log "Waiting for all healthchecks (timeout $${HEALTH_TIMEOUT}s)"
	deploy_wait_healthy

	deploy_smoke_test
	# Healthy containers are not enough: the public APIs must answer, and the
	# running containers must be EXACTLY the manifest's digests. Failing either
	# triggers the automatic rollback to the previous release.
	rel_api_health
	rel_verify_running
	deploy_tag_latest

	# State BEFORE the last-good marker (the marker is the commit point): which
	# services this deploy actually left on Rust, after any per-service fallback.
	rust_write_list "$$RUST_STATE_FILE" "$${RUST_ACTIVE[*]}"
	if [ -n "$$RELEASE_ACTIVE_MANIFEST" ]; then
		# Written BEFORE last-good: it only counts while its tag equals last-good's.
		printf '%s %s\n' "$$RELEASE_ID" "$$IMAGE_TAG" > "$$DEPLOY_STATE_DIR/last-good-release.tmp.$$$$"
		mv -f "$$DEPLOY_STATE_DIR/last-good-release.tmp.$$$$" "$$DEPLOY_STATE_DIR/last-good-release"
	fi
	local marker_tmp="$${DEPLOY_LAST_GOOD}.tmp.$$"
	printf '%s\n' "$$IMAGE_TAG" > "$$marker_tmp"
	mv -f "$$marker_tmp" "$$DEPLOY_LAST_GOOD"
	trap - ERR
	log "Pruning old image tags (keeping $$KEEP_IMAGE_TAGS per service: current + previous)"
	PREV_GOOD_TAG="$$prev_tag" deploy_prune_old_images
	rel_prune || true

	log "Deployed $$new_sha successfully."
}

$(RELEASE_LIB)

endef

# `make prod-deploy IMAGE_TAG=x` (or IMAGE_TAG from the environment — Make
# auto-exports both forms into the recipe) must win over the git-HEAD-derived
# default. Same $(origin) trick prod-build already uses above: the top-level
# `IMAGE_TAG := $(shell cat .deploy/last-good ...)` sets origin to "file" —
# if a caller supplied their own, origin is "command line"/"environment
# override" instead, and REQUESTED_TAG below captures it. REQUESTED_TAG is
# deliberately NOT $(IMAGE_TAG) itself: that variable is fixed at Make-parse
# time (before this run's `git fetch` even happens), and deploy_run needs to
# fall back to the POST-fetch HEAD, not the pre-fetch one — so the fallback
# has to happen in bash, at bash's own runtime, exactly like the script did.
ifeq ($(origin IMAGE_TAG),file)
prod-deploy: REQUESTED_TAG :=
else
prod-deploy: REQUESTED_TAG := $(IMAGE_TAG)
endif

# Unattended by design (no confirm prompt): this is what CI/Jenkins runs
# non-interactively on every push, exactly like scripts/deploy-prod.sh always
# was — an interactive "Are you sure? [y/N]" would just hang on EOF and break
# every automatic deploy. Its safeguards are the guard/lock/health/smoke/
# rollback machinery below, not a prompt.
prod-deploy:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	REQUESTED_TAG="$(REQUESTED_TAG)"
	exec 9>"$$DEPLOY_LOCK_FILE"
	flock -n 9 || die "another deploy is already running (lock: $$DEPLOY_LOCK_FILE)"
	deploy_guard
	deploy_run

prod-guard:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	deploy_guard
	echo "OK — on Prod-Sid with a clean working tree (or DEPLOY_ALLOW_DIRTY=1)."

# Standalone, read-only: checks .env/.env.prod and live Vault reachability for
# the same encryption-config gap that caused the 2026-10-30 auth-svc rollback,
# without fetching, building, or touching any container. Run this after
# editing .env.prod and before `make prod-deploy`.
prod-env-check:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	deploy_env_guard
	deploy_ensure_grafana_password
	echo "OK — DATA_KEK_PROVIDER is production-ready and GRAFANA_ADMIN_PASSWORD is set."

prod-fetch:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	deploy_fetch
	echo "Fast-forwarded to $$(git rev-parse --short HEAD)."

prod-deploy-images:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	IMAGE_TAG="$(IMAGE_TAG)"; export IMAGE_TAG
	deploy_build_or_pull_images

prod-deploy-core:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	IMAGE_TAG="$(IMAGE_TAG)"; export IMAGE_TAG
	deploy_core

prod-deploy-web:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	IMAGE_TAG="$(IMAGE_TAG)"; export IMAGE_TAG
	deploy_web_bundle
	deploy_wait_healthy nginx

prod-health:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	IMAGE_TAG="$(IMAGE_TAG)"; export IMAGE_TAG
	log "Waiting for healthchecks (timeout $${HEALTH_TIMEOUT}s)"
	deploy_wait_healthy
	echo "All services healthy."

prod-smoke:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	deploy_smoke_test
	echo "Smoke test passed."

# Does NOT reset git state (see deploy_rollback's own header above) — only
# prod-deploy's automatic, failure-triggered rollback does that, because only
# it knows which commit this run actually started from.
prod-rollback:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	prev_tag="$${ROLLBACK_TAG:-$$(cat "$$DEPLOY_LAST_GOOD" 2>/dev/null || true)}"
	deploy_rollback "" "$$prev_tag"
	if [ -n "$${ROLLBACK_TAG:-}" ]; then
		# An explicit target (release-rollback after a deploy that already
		# advanced last-good): record it, so the NEXT deploy knows what is live.
		printf '%s\n' "$$prev_tag" > "$$DEPLOY_LAST_GOOD.tmp.$$$$"
		mv -f "$$DEPLOY_LAST_GOOD.tmp.$$$$" "$$DEPLOY_LAST_GOOD"
	fi
	echo "Rollback finished — production is back on $$prev_tag."

prod-prune:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	IMAGE_TAG="$(IMAGE_TAG)"
	deploy_prune_old_images
	echo "Pruned old SHA-tagged images (kept $$KEEP_IMAGE_TAGS per service)."

# ── Rust-first operations (docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md §10) ────────────────────
# Which image does each service run right now? Read-only.
prod-rust-status:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	echo "Rust (last good deploy):  $$(rust_read_list "$$RUST_STATE_FILE")"
	echo "Pinned to Go/Python:      $$(rust_read_list "$$RUST_DISABLED_FILE")"
	echo
	compose ps --format 'table {{.Service}}\t{{.Image}}\t{{.Status}}' "$${HEALTH_SERVICES[@]}"

# Put ONE service back on its Go/Python image right now, and keep it there:
# later `make prod-deploy` runs skip its Rust build until `prod-rust-enable`.
#   make prod-fallback service=integrations-svc
prod-fallback:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	svc="$(service)"
	[ -n "$$svc" ] || die "usage: make prod-fallback service=<name>   (see: make prod-rust-status)"
	exec 9>"$$DEPLOY_LOCK_FILE"
	flock -n 9 || die "another deploy is already running (lock: $$DEPLOY_LOCK_FILE)"
	tag="$$(cat "$$DEPLOY_LAST_GOOD" 2>/dev/null || true)"
	[ -n "$$tag" ] || die "no $$DEPLOY_LAST_GOOD - cannot tell which image tag is live."
	IMAGE_TAG="$$tag"; export IMAGE_TAG
	RUST_ACTIVE=($$(rust_read_list "$$RUST_STATE_FILE"))
	rust_in_active "$$svc" || die "$$svc is not running its Rust build (Rust services: $${RUST_ACTIVE[*]:-none})."
	rust_drop "$$svc"
	if ! $(SUDO) docker image inspect "$$REGISTRY_PREFIX/$$svc:$$tag" >/dev/null 2>&1; then
		[ "$$(git rev-parse "$$tag^{commit}" 2>/dev/null)" = "$$(git rev-parse HEAD)" ] || \
			die "no Go/Python image $$svc:$$tag on this host, and HEAD is not that commit - check out $$tag, or set IMAGE_TAG to a tag that has one."
		log "Building the Go/Python image of $$svc at $$tag"
		compose build "$$svc"
	fi
	log "Switching $$svc to its Go/Python image"
	compose up -d --no-deps "$$svc"
	deploy_wait_healthy "$$svc"
	rust_write_list "$$RUST_STATE_FILE" "$${RUST_ACTIVE[*]}"
	disabled="$$(rust_read_list "$$RUST_DISABLED_FILE")"
	case " $$disabled " in *" $$svc "*) ;; *) rust_write_list "$$RUST_DISABLED_FILE" "$$disabled $$svc";; esac
	echo "$$svc is on Go/Python and pinned there. Undo: make prod-rust-enable service=$$svc, then make prod-deploy."

prod-rust-enable:
	@set -Eeuo pipefail
	$(DEPLOY_LIB)
	svc="$(service)"
	[ -n "$$svc" ] || die "usage: make prod-rust-enable service=<name>"
	keep=""
	for s in $$(rust_read_list "$$RUST_DISABLED_FILE"); do [ "$$s" = "$$svc" ] || keep="$$keep $$s"; done
	rust_write_list "$$RUST_DISABLED_FILE" "$$keep"
	echo "$$svc is no longer pinned to Go/Python; the next make prod-deploy builds its Rust image again."

# ── Combo / shortcut targets ─────────────────────────────────────────────────
dev:
	$(MAKE) dev-up
	$(MAKE) wait

	$(MAKE) dev-ps
	@echo "Dev stack healthy. Web UI: 'make web-dev'  |  Desktop: 'make desktop-dev'"

prod:
	$(MAKE) prod-up
	$(MAKE) prod-ps

# ── Client apps ──────────────────────────────────────────────────────────────
# There is no native mobile workspace in this repo — phones use the responsive
# web app; web-build is what ships to them (in prod, via the web-builder
# compose service, not from a laptop).
web-dev:
	npm run web

# A plain `npm run build` runs in production mode, which apps/web/vite.config.ts
# refuses without the VITE_*_BASE/VITE_WS_URL service URLs — the web-builder
# compose service gets those from `env_file: .env.prod`, but this target runs
# directly on the host, so source BOTH env files into this shell first (same
# precedence as PROD_COMPOSE: .env then .env.prod, so .env.prod wins).
web-build:
	set -a; test -f .env && . ./.env; test -f .env.prod && . ./.env.prod; set +a
	npm run build -w @taskboard/web

# Rebuilds the web bundle from the working tree and PUBLISHES it to the live
# site: the one-shot web-builder writes into the web_dist volume, then nginx
# (which serves it) needs a RECREATE, not just an `up` — nginx's own container
# config doesn't change when the volume's CONTENTS do, so a plain `up` sees it
# as unchanged and leaves the stale bundle serving. One confirm covers both
# steps; they are only ever meaningful run together. User-facing, hence the
# gate — same reasoning as desktop-release below.
web-release:
	$(call confirm,rebuild the web bundle from the working tree and PUBLISH it to the live site)
	$(PROD_COMPOSE) up --no-build --no-deps web-builder
	$(PROD_COMPOSE) up -d --no-build --force-recreate --no-deps nginx

desktop-dev:
	npm run desktop

desktop-build:
	npm run package -w @taskboard/desktop

# CI (release.yml) is the normal path: it builds+signs Windows on the
# dedicated self-hosted runner and Linux/macOS on GitHub-hosted runners, with
# no VPS secrets anywhere in that build. desktop-release-local below is the
# documented fallback for when that path is unavailable (no runner
# registered, GitHub outage, secrets rotated) — it runs entirely on whatever
# host invokes `make`, using scripts/publish-desktop.sh exactly as that
# script's own header describes. It never builds/signs macOS (Apple requires
# that step run on macOS itself) and never touches CI secrets.
desktop-release:
	@set -Eeuo pipefail
	if ! command -v gh >/dev/null 2>&1; then
		echo "✗ GitHub CLI (gh) is required; no VPS build/publish fallback is available." >&2
		exit 1
	fi
	if ! gh auth status >/dev/null 2>&1; then
		echo "✗ Authenticate GitHub CLI first with 'gh auth login'." >&2
		exit 1
	fi
	if ! gh workflow view release.yml >/dev/null 2>&1; then
		echo "✗ release.yml is not registered/available in this repository." >&2
		exit 1
	fi
	branch="$$(git branch --show-current)"
	if [ -z "$$branch" ]; then
		echo "✗ Cannot dispatch from a detached HEAD; check out a branch first." >&2
		exit 1
	fi
	if [ "$(build_only)" = "true" ]; then
		gh workflow run release.yml --ref "$$branch" -f build_only=true
	elif [ "$(build_only)" = "false" ]; then
		printf '\nThis dispatch can sign and publish production desktop artifacts.\nType RELEASE to continue: '
		read -r confirmation
		if [ "$$confirmation" != "RELEASE" ]; then
			echo "Aborted — nothing was dispatched."
			exit 1
		fi
		gh workflow run release.yml --ref "$$branch"
	else
		echo "✗ build_only must be exactly 'true' or 'false'." >&2
		exit 2
	fi

# Builds Linux (AppImage+deb) and Windows (nsis, via Wine — unsigned: signing
# needs the SSL.com eSigner credentials that only ever live in CI) on
# whichever machine runs `make`, then publishes to the live downloads dir
# with scripts/publish-desktop.sh. macOS is skipped: Apple requires a .dmg be
# produced and signed on macOS, and leaving its feed untouched leaves mac
# users exactly where they are instead of pointing them at something that
# doesn't exist.
# Runs inside the EXACT image digest that produced every known-good release
# through 0.3.24 (Node 24.15.0 / npm 11.12.1 / Wine 11.0) — pinned by digest,
# not the floating `:wine` tag, so this cannot silently drift again. Host-
# level Wine/Node are no longer involved at all, which is what makes this
# portable across a VPS→VM migration: `scripts/setup-desktop-build-env.sh`
# pulls the same image on any new host, and this target behaves identically
# everywhere. See scripts/desktop-build-in-container.sh for the build body.
DESKTOP_BUILD_IMAGE := electronuserland/builder@sha256:41ae540902461b6cbc988987db79547fcc10cda04d2a6c6367504f59d4b37c64

# Shared by every target that runs the pinned desktop-build image
# (desktop-release-local, desktop-build-local, desktop-release-macos,
# desktop-release-macos-smoketest): verifies the EXACT pinned digest is
# present and, if not, runs scripts/setup-desktop-build-env.sh automatically
# instead of making the user do it by hand first. A `define` block (like
# DEPLOY_LIB above) so there is one copy of the logic, textually inlined into
# each target's own recipe. Idempotent: re-checks the digest after
# provisioning and only pulls when it's actually missing; a provisioning
# failure (bad pull, no docker daemon, etc.) aborts the target with the
# script's own exit status instead of falling back to any other image.
define DESKTOP_BUILD_ENV_CHECK
ensure_desktop_build_image() {
	echo "▶ Checking pinned desktop-build environment..."
	if $(SUDO) docker image inspect $(DESKTOP_BUILD_IMAGE) >/dev/null 2>&1; then
		return 0
	fi
	echo "⚠ Pinned desktop-build image not found."
	echo "▶ Automatically provisioning desktop-build environment..."
	set +e
	bash scripts/setup-desktop-build-env.sh
	local status=$$?
	set -e
	if [ "$$status" -ne 0 ]; then
		echo "✗ scripts/setup-desktop-build-env.sh failed (exit $$status)." >&2
		exit "$$status"
	fi
	if ! $(SUDO) docker image inspect $(DESKTOP_BUILD_IMAGE) >/dev/null 2>&1; then
		echo "✗ Provisioning ran but the pinned desktop-build image is still not present." >&2
		exit 1
	fi
	echo "✓ Desktop-build environment successfully provisioned."
}
endef

desktop-release-local:
	@set -Eeuo pipefail
	$(DESKTOP_BUILD_ENV_CHECK)
	ensure_desktop_build_image
	export BACKUP_RETENTION="$(BACKUP_RETENTION)"
	: "$${BACKUP_RETENTION:?set BACKUP_RETENTION to the number of publish backups to retain}"
	printf '\nThis builds and PUBLISHES production desktop artifacts from the working tree, inside the pinned desktop-build image.\nType RELEASE to continue: '
	read -r confirmation
	if [ "$$confirmation" != "RELEASE" ]; then
		echo "Aborted — nothing was built or published."; exit 1
	fi
	DOWNLOADS_DIR="$${DEST:-/home/ubuntu/BlissWork/downloads}"
	BACKUP_DIR_HOST="$${BACKUP:-/home/ubuntu/BlissWork/downloads-backup}"
	$(SUDO) docker run --rm --init \
		-v "$(CURDIR):/workspace" \
		-v desktop_node_modules:/workspace/node_modules \
		-v desktop_electron_cache:/root/.cache/electron \
		-v desktop_builder_cache:/root/.cache/electron-builder \
		-v "$$DOWNLOADS_DIR:/downloads" \
		-v "$$BACKUP_DIR_HOST:/downloads-backup" \
		-e BACKUP_RETENTION="$$BACKUP_RETENTION" \
		-e DESKTOP_VERSION="$${DESKTOP_VERSION:-}" \
		-e TB_GOOGLE_API_KEY="$${TB_GOOGLE_API_KEY:-}" \
		-e HOST_UID="$$(id -u)" -e HOST_GID="$$(id -g)" \
		-w /workspace \
		$(DESKTOP_BUILD_IMAGE) \
		bash scripts/desktop-build-in-container.sh

# Same container, same build, same checks as desktop-release-local — it stops
# before publishing. /downloads is mounted READ-ONLY (only used to derive the
# next version) and the backup dir is not mounted, so this target cannot change
# the live feed even if DESKTOP_PUBLISH were ignored.
desktop-build-local:
	@set -Eeuo pipefail
	$(DESKTOP_BUILD_ENV_CHECK)
	ensure_desktop_build_image
	DOWNLOADS_DIR="$${DEST:-/home/ubuntu/BlissWork/downloads}"
	$(SUDO) docker run --rm --init \
		-v "$(CURDIR):/workspace" \
		-v desktop_node_modules:/workspace/node_modules \
		-v desktop_electron_cache:/root/.cache/electron \
		-v desktop_builder_cache:/root/.cache/electron-builder \
		-v "$$DOWNLOADS_DIR:/downloads:ro" \
		-e BACKUP_RETENTION="$(BACKUP_RETENTION)" \
		-e DESKTOP_PUBLISH=0 \
		-e DESKTOP_VERSION="$${DESKTOP_VERSION:-}" \
		-e TB_GOOGLE_API_KEY="$${TB_GOOGLE_API_KEY:-}" \
		-e HOST_UID="$$(id -u)" -e HOST_GID="$$(id -g)" \
		-w /workspace \
		$(DESKTOP_BUILD_IMAGE) \
		bash scripts/desktop-build-in-container.sh

# Read-only: the same three release gates the build runs, re-run against the
# existing apps/desktop/release output with host node. Changes nothing.
desktop-check:
	@set -Eeuo pipefail
	node scripts/check-release-artifacts.mjs apps/desktop/release
	node scripts/check-packaged-fuses.mjs apps/desktop/release
	node scripts/check-packaged-renderer.mjs apps/desktop/release

# Read-only: fetches the PUBLIC feed and checks it. Safe to run any time.
desktop-verify-published:
	@bash scripts/verify-published-desktop.sh

# UNSIGNED macOS .app + .zip packaging, built FROM this Linux host inside the
# same pinned desktop-build image as desktop-build-local, for dev/smoke-test/
# inspection only — never production. No DMG, no signing, no notarization.
# Never added to desktop-release/desktop-release-local: those remain
# Windows+Linux only, byte-for-byte unchanged. Output goes to
# release-macos-linux-build/ at the repo root, never apps/desktop/release.
# See docs/macos/MACOS_LINUX_APP_PACKAGING.md.
#
# Builds AND publishes in one command: (1) build both archs via the existing
# build script unchanged, (2) validate + atomically publish both zips to the
# live /downloads directory under their fixed testing filenames (both-or-
# neither — see scripts/publish-macos-testing-builds.sh), (3) verify both
# public domains actually serve the new bytes. Any stage failing stops the
# ones after it and exits non-zero; nothing partial is ever published.
desktop-release-macos:
	@set -Eeuo pipefail
	$(DESKTOP_BUILD_ENV_CHECK)
	ensure_desktop_build_image
	echo "[1/3] Building macOS arm64 + x64 (unsigned, from Linux)..."
	bash scripts/desktop-build-macos-linux.sh release
	echo "[1/3] SUCCESS"
	echo
	echo "[2/3] Validating and publishing unsigned testing builds..."
	bash scripts/publish-macos-testing-builds.sh
	echo "[2/3] SUCCESS"
	echo
	echo "[3/3] Verifying public downloads..."
	bash scripts/verify-macos-testing-publish.sh
	echo "[3/3] SUCCESS"
	echo
	echo "Both macOS testing builds successfully built and published."

# Publish-only: (re-)validate and publish an already-built
# release-macos-linux-build/ output without rebuilding. Not part of the
# normal desktop-release-macos flow — for retrying a publish after a
# transient failure (e.g. the live-verification stage) without paying for
# another full container build.
desktop-publish-macos-testing:
	@set -Eeuo pipefail
	bash scripts/publish-macos-testing-builds.sh
	bash scripts/verify-macos-testing-publish.sh

# Same as desktop-release-macos but labels output artifacts as smoke-test
# builds (filename suffix only) — same unsigned, non-production process.
desktop-release-macos-smoketest:
	@set -Eeuo pipefail
	$(DESKTOP_BUILD_ENV_CHECK)
	ensure_desktop_build_image
	bash scripts/desktop-build-macos-linux.sh smoketest

# The REAL macOS release: signed, notarized, run on an Apple Silicon Mac, no
# GitHub Actions and no VPS build step (desktop-release-macos above is a
# separate, permanently-unsigned dev/smoke-test path and is untouched by
# this). Mirrors desktop-release-local's shape exactly — same confirmation
# prompt, same scripts/publish-desktop.sh at the end — just native instead of
# containerized, because signing+notarizing a macOS app can only happen on
# macOS. See scripts/desktop-release-macos-local.sh and docs/DESKTOP_RELEASE.md.
desktop-release-macos-local:
	@set -Eeuo pipefail
	export BACKUP_RETENTION="$(BACKUP_RETENTION)"
	: "$${BACKUP_RETENTION:?set BACKUP_RETENTION to the number of publish backups to retain}"
	printf '\nThis builds and PUBLISHES the signed, notarized production macOS artifact from the working tree, natively on this Mac.\nType RELEASE to continue: '
	read -r confirmation
	if [ "$$confirmation" != "RELEASE" ]; then
		echo "Aborted — nothing was built or published."; exit 1
	fi
	bash scripts/desktop-release-macos-local.sh

# Same build+sign+notarize+verify as desktop-release-macos-local, on a Mac,
# WITHOUT publishing. No prompt. Output: apps/desktop/release.
desktop-build-macos-local:
	@set -Eeuo pipefail
	DESKTOP_PUBLISH=0 bash scripts/desktop-release-macos-local.sh

# ── Utilities (exec/clean are service-aware; env=prod switches stack) ────────
exec:
	@test -n "$(service)" || { echo "usage: make exec service=<name> [env=prod]"; exit 1; }
	$(COMPOSE) exec $(service) sh -c 'command -v bash >/dev/null && exec bash || exec sh'

clean:
ifeq ($(env),prod)
	$(call confirm,remove the stopped/created containers of $(if $(service),prod service $(service),the PROD stack))
endif
	$(COMPOSE) rm -f $(service)

# Dangling images and build cache on the ONE shared Docker daemon — this
# always affects BOTH stacks together; service=/env= have no effect here
# (docker image/builder prune have no per-project or per-service scope).
# Never `image prune -a`: rollback is `IMAGE_TAG=<previous> up -d`, which
# needs the old tags kept on disk.
prune:
	$(SUDO) docker image prune -f
	$(SUDO) docker builder prune -f

# ── Legacy dev shortcuts (kept as-is, routed through DEV_COMPOSE for sudo) ───
env:
	@test -f .env || cp .env.example .env

keys:
	@npm run gen:keys --silent

up: env keys
	$(DEV_COMPOSE) up -d --build
	$(MAKE) wait
	$(MAKE) seed
	@echo "Stack is up. Web: run 'npm run web'  |  Desktop: run 'npm run desktop'"

wait:
	@bash scripts/wait-for.sh

seed:
	@npm run seed --silent

demo:
	@npm run demo --silent

logs:
	$(DEV_COMPOSE) logs -f

ps:
	$(DEV_COMPOSE) ps

down:
	$(DEV_COMPOSE) down

reset:
	$(DEV_COMPOSE) down -v

test:
	npm test --silent
	node --test services/graph-gw/test/routeLabels.node.mjs services/graph-gw/test/shutdown-config.node.mjs infra/observability/tests/prometheus-discovery.node.mjs
	node --test scripts/tests/ci-regressions.test.mjs
	python3 scripts/tests/test_send_alert.py
	node scripts/check-migrations.mjs
	node scripts/check-locales.mjs
	node scripts/check-no-office-readers.mjs
	node scripts/check-jenkins-images.mjs
	node --test scripts/ci/*.test.mjs
	node scripts/check-alertmanager-prod.mjs

# vitest's glob (**/*.{test,spec}.?(c|m)[jt]s?(x)) never matches *.node.mjs, so
# these three real, passing node:test files were never run by anything -
# `make test` above runs them too; this target exists to run just them.
check-node-tests:
	node --test services/graph-gw/test/routeLabels.node.mjs services/graph-gw/test/shutdown-config.node.mjs infra/observability/tests/prometheus-discovery.node.mjs

check-migrations:
	node scripts/check-migrations.mjs

# Every locale must mirror locales/en (keys, placeholders, plural forms) — see docs/I18N.md.
check-i18n:
	node scripts/check-locales.mjs

# Office files may only be read inside the Office Document Sandbox (services/doc-converter).
check-office-readers:
	node scripts/check-no-office-readers.mjs

# Jenkinsfile IMAGES must include every deployed image and cover every Dockerfile COPY source.
check-jenkins-images:
	node scripts/check-jenkins-images.mjs

# The Jenkins release tooling (manifest, digest verification, security gate, disk
# guard, digest deploy/rollback logic) tested against stub docker/ssh/registry.
check-ci-scripts:
	node --test scripts/ci/*.test.mjs

# Prod Alertmanager must use the prod config and a fail-closed secret receiver, never the dev sink.
check-alertmanager-prod:
	node scripts/check-alertmanager-prod.mjs

# One release, many domains: build once, sync every target, verify, record.
include Makefile.release
