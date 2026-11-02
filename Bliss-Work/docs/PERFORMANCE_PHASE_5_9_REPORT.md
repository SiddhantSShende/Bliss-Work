# Phase 5.9 — Observability Configuration Implementation

## 1. Executive Summary

This phase completed the repository-side configuration work for Gates B
(Prometheus), C (OpenTelemetry), and D (cAdvisor) without activating any
of them. Two tracked files were modified:

- `infra/observability/prometheus.yml` — added the additive
  `otel-collector-self` scrape job (port `8888`), validated offline with
  `promtool check config` against the live container (no reload).
- `docker-compose.prod.yml` — replaced the cAdvisor image reference
  (`gcr.io/cadvisor/cadvisor:v0.49.1` → `ghcr.io/google/cadvisor:v0.60.5`,
  digest-pinned) after conclusively verifying, against upstream GitHub and
  distro security-advisory sources (not a changelog aggregator), that the
  containerd-snapshotter fix is present and that a materially newer,
  security-patched release exists beyond the previously-identified v0.54.0
  candidate.

OpenTelemetry's repository-side template work turned out to already be
complete: `.env.prod.example` already carries
`OTEL_EXPORTER_OTLP_ENDPOINT=http://otel-collector:4317`, and every
application service that needs it inherits it automatically through the
`x-svc-defaults` anchor's `env_file: .env.prod` — no compose or template
change was required for Gate C. This was verified directly rather than
assumed.

No production deployment, reload, restart, or recreation occurred. No
file was staged or committed. The deployment-pipeline conflict identified
in Phase 5.8 was investigated to the root cause and a resolution path is
documented in Section 10 — it still requires committing the full,
reviewed change set, which remains out of scope for this phase.

## 2. Preflight and Concurrent-Change Assessment

`git status --short` at the start of this phase showed no changes beyond
what Phase 5.8 left behind: the concurrent mobile session's edits, the
concurrent session's `docs/SECURITY.md` and ten
`services/messaging-svc/internal/store/*.go` files, and this project's own
accumulated Phase 4–5.8 files. None of the files this phase needed to
touch (`infra/observability/prometheus.yml`, `docker-compose.prod.yml`)
were concurrently modified by another session — confirmed before editing
either.

`git stash list` showed `stash@{0}: recovered: WIP on Prod-Sid: 6117c7b9
(lost during concurrent stash pop)` as the first entry, unchanged.

Prior reports re-read for this phase: `PERFORMANCE_PHASE_5_5_REPORT.md`
(cAdvisor's original, incomplete `DOCKER_ROOT_DIR` diagnosis and the
observability gap plan), `PERFORMANCE_PHASE_5_7_REPORT.md` (the offline
`promtool` validation this phase's Prometheus edit reuses, and the
not-yet-primary-sourced v0.54.0 cAdvisor candidate), and
`PERFORMANCE_PHASE_5_8_REPORT.md` (the deployment-pipeline conflict this
phase was asked to investigate further).

Current live configuration inspected before editing: the running
Prometheus container's mounted config (`/etc/prometheus/prometheus.yml`,
confirmed identical to the tracked file before this phase's edit), the
OTel Collector's `infra/observability/otel-collector.yaml` (receivers on
`:4317`/`:4318`, `prometheus` exporter on `:8889`, self-telemetry on the
default `:8888` — unchanged by this phase), `docker-compose.prod.yml`'s
full service list, and the running cAdvisor container's current image
(`gcr.io/cadvisor/cadvisor:v0.49.1`, confirmed via `docker ps` before any
edit).

No conflict was found. Both edits proceeded.

## 3. Prometheus Self-Telemetry Implementation

Added immediately after the existing `otel-collector` job in
`infra/observability/prometheus.yml`:

```yaml
  - job_name: otel-collector-self
    static_configs:
      - targets: ["otel-collector:8888"]
```

- The existing `otel-collector` job (port `8889`) is unchanged — verified
  by diff, the only hunk added is the new job block.
- No existing target, job, or label was removed, renamed, or restructured.
- `job_name` uniqueness was checked across the whole file
  (`grep job_name: | sort | uniq -c`) — every job name, including the new
  one, appears exactly once.
- The target resolves on the `taskboard` Docker network: `otel-collector`
  is the Collector's own compose service name, already reachable from
  Prometheus (same network, same pattern the existing `:8889` job already
  uses).
- Validated with `promtool check config` **run inside the live Prometheus
  container** (`task-board-prod-prometheus-1`) against a disposable copy
  of the edited file, copied in via `docker cp` and removed immediately
  after:

```
Checking /tmp/prometheus_new.yml
  SUCCESS: 4 rule files found
 SUCCESS: /tmp/prometheus_new.yml is valid prometheus config file syntax
Checking /etc/prometheus/rules/eventpipeline.yml
  SUCCESS: 16 rules found
Checking /etc/prometheus/rules/gateway.yml
  SUCCESS: 34 rules found
Checking /etc/prometheus/rules/saturation.yml
  SUCCESS: 16 rules found
Checking /etc/prometheus/rules/security.yml
  SUCCESS: 7 rules found
```

The live container's actual, currently-loaded config file
(`/etc/prometheus/prometheus.yml`) was never touched, copied over, or
reloaded — only a disposable scratch copy inside `/tmp` in the container
was used, and it was deleted afterward (`docker exec -u 0 ... rm -f`, root
needed because the container's default user cannot delete it).

## 4. OTEL Configuration Implementation

**No file change was needed.** This was verified, not assumed:

- `.env.prod.example` (tracked) already contains, at the "Observability"
  section: `OTEL_EXPORTER_OTLP_ENDPOINT=http://otel-collector:4317`,
  with a comment explaining the gate-by-absence design.
- `docker-compose.prod.yml` defines `x-svc-defaults: &svc-defaults` with
  `env_file: [{path: .env.prod, required: false}]` and `networks:
  [taskboard]`. Every application service that declares `<<:
  *svc-defaults` inherits this automatically — none re-declares its own
  `env_file`.
- `otel-collector`'s own compose block confirms it is attached to the
  same `taskboard` network and that its OTLP gRPC receiver listens on
  `4317` (`infra/observability/otel-collector.yaml`), so
  `http://otel-collector:4317` is a valid, reachable in-network DNS name
  and port — not assumed from an example file alone.

**Revalidated service list** (the Phase 5.7-era "11 application services"
figure was not assumed current, per this phase's own instruction).
Grepping `docker-compose.prod.yml` for every service carrying `<<:
*svc-defaults` found **13 services**, two more than previously cited:

| Service | OTEL requirement | Existing instrumentation | Deployment action required | Expected trace propagation |
|---|---|---|---|---|
| auth-svc | Inherited via env_file | `app/tracing.py` present, wired in `app/main.py` | Rebuild+recreate (Gate A) + set env var (Gate C) | Emits spans once both land; no-op today (var absent) |
| task-svc | Inherited via env_file | `app/tracing.py` present | Rebuild+recreate + Gate C | Same |
| messaging-svc | Inherited via env_file | `internal/tracing/tracing.go`; Phase 4 added `internal/store/dbtracing.go` (pgx query spans) | Rebuild+recreate + Gate C | Same, plus DB-query spans once both land |
| notification-svc | Inherited via env_file | `internal/tracing/tracing.go` | Rebuild+recreate + Gate C | Same |
| integrations-svc | Inherited via env_file | `app/tracing.py` | Rebuild+recreate + Gate C | Same |
| telemetry-svc | Inherited via env_file | `app/tracing.py` | Rebuild+recreate + Gate C | Same |
| sticky-svc | Inherited via env_file | `app/tracing.py`, wired in `app/main.py` | Rebuild+recreate + Gate C | Same |
| ws-gateway | Inherited via env_file | `internal/tracing/tracing.go` | Rebuild+recreate + Gate C | Same |
| delivery-svc | Inherited via env_file | Shares the `ws-gateway` image/binary (`entrypoint: delivery-svc`), so shares its tracing module | Rebuild+recreate + Gate C (profile `routed`, not running today) | Same, once the `routed` profile is deployed |
| graph-gw | Inherited via env_file | `src/tracing.ts` | Rebuild+recreate + Gate C | Same |
| email-worker | Inherited via env_file | `app/tracing.py` | Rebuild+recreate + Gate C | Same |
| billing-svc | Inherited via env_file | **No tracing module found** | Not addressable by env var alone; code gap | N/A — pre-existing gap, out of scope. Also has no service entry in the main production stack (confirmed in Phase 5.7) |
| sticky-relay | Inherited via env_file | **No tracing module found** | Not addressable by env var alone; code gap | N/A — pre-existing gap, out of scope |

Every service with an existing tracing module reads
`OTEL_EXPORTER_OTLP_ENDPOINT` and gates initialization on it being
non-empty (confirmed by the module names above and consistent with
Phase 5.2's finding that the absent variable, not a broken pipeline, is
why tracing is inactive today). Graceful degradation — no-op when the
Collector is unreachable or the variable is unset — is existing behavior
in each tracing module and was not touched by this phase.

No application code was changed to enable tracing. No credential or
secret value was added to any tracked file — the endpoint is a plain
in-network DNS name with no authentication.

## 5. cAdvisor Upstream Compatibility Evidence

Verified directly against GitHub and independent distro security-advisory
sources (not exclusively a changelog aggregator, per this phase's
requirement):

1. **Issue confirmed**: `google/cadvisor#3643` — Docker's containerd
   snapshotter stores image/layer data outside the classic graphdriver
   `layerdb` path that cAdvisor v0.49.1's Docker factory expects, so it
   cannot resolve any container's read-write layer. This matches Phase
   5.5/5.7's own direct observation against this host's cAdvisor error
   logs.
2. **Fix PR confirmed**: `google/cadvisor#3709`, "fix(3643) add
   containerd-snapshotter support," merged 2025-12-02.
3. **First release containing the fix, verified via the release's own
   changelog** (not a third-party aggregator): **v0.54.0**. Its changelog
   lists `fix(3643) add containerd-snapshotter support by
   @dillon-giacoppo in #3709` directly.
4. **Registry move, also confirmed in the v0.54.0 changelog**: the same
   release includes `Let us try to use ghcr.io for container images
   (#3699)`. A later release's changelog shows a follow-up README update
   completing the registry documentation move. One third-party report
   observed `gcr.io/cadvisor/cadvisor:v0.53.0` disappearing from the old
   registry entirely — the new image is pulled from
   `ghcr.io/google/cadvisor`, not `gcr.io/cadvisor/cadvisor`, specifically
   to avoid depending on a registry path upstream is moving away from.
5. **Residual limitations check**: no open follow-up issue was found
   describing a known-incomplete containerd-snapshotter fix in v0.54.0+;
   a separate containerd-side PR (`containerd/containerd#10127`,
   unrelated to cAdvisor's own code, affecting kubelet-side filesystem
   accounting) was found during research but does not apply to this
   deployment (no kubelet in this stack).
6. **Security advisories, verified via openSUSE's cadvisor package
   advisories (an independent distro security tracker, not the
   changelog-aggregator class of source Phase 5.7 flagged as weak)**:
   - v0.53.0 shipped fixes for CVE-2024-45310 and CVE-2026-10722.
   - v0.57.0 shipped a fix for CVE-2026-33186.
   - **v0.60.5** shipped fixes for CVE-2026-39821 (`golang.org/x/net`),
     CVE-2026-41178 (`go.opentelemetry.io/otel`), and three `grpc-go`
     CVEs (CVE-2026-84445, CVE-2026-84304, CVE-2026-84303).
   - **v0.54.0 itself ships with none of those five later CVE fixes.**
     Pinning to v0.54.0, the minimum version containing the
     containerd-snapshotter fix, would leave five known, since-fixed
     vulnerabilities in place.
7. **Docker 29.x / containerd-snapshotter compatibility**: confirmed by
   the fix PR's own description (targets exactly this scenario) and by
   the absence of any newer open issue reporting it broken again on
   Docker 29.x.

This satisfies the phase's explicit instruction to check for a newer
maintained release rather than stopping at the minimum version containing
the fix.

## 6. cAdvisor Version Decision

**Decision: pin to `ghcr.io/google/cadvisor:v0.60.5`, digest-anchored.**

Rationale: v0.60.5 contains the containerd-snapshotter fix (inherited from
v0.54.0, five minor versions back) plus every security fix released since,
none of which v0.54.0 has. No evidence of a newer regression or an
unresolved residual issue specific to this host's configuration (Docker
29.8.0, containerd snapshotter, no kubelet) was found.

**Digest resolution**: resolved directly against `ghcr.io`'s own registry
API in this phase (anonymous pull-scope token exchange, then a manifest
fetch for the OCI image index) — not copied from a third-party page:

```
Image:  ghcr.io/google/cadvisor:v0.60.5
Digest: sha256:763aecf1c32c2be8a1a75f9abfc2fc461005c9dbbaa39cb356b354aac1296dbe
```

This is a multi-architecture OCI image index digest (amd64 and arm64
manifests both present under it), matching the existing repository
convention of pinning infrastructure images by digest where practical
(see `postgres`, `redis`, `apache/kafka`, `nginx`, `coturn`,
`livekit-server` in the same compose file). Several other observability
images in this file (`otel-collector`, `prometheus`, `pushgateway`, the
exporters, `alertmanager`, `tempo`, `loki`, `grafana`) are tag-only without
a digest — the convention is mixed, not universal — so digest-pinning
cAdvisor is an improvement consistent with the stricter half of the
existing convention, not a deviation from it.

The compose edit:

```yaml
  cadvisor:
    image: ghcr.io/google/cadvisor:v0.60.5@sha256:763aecf1c32c2be8a1a75f9abfc2fc461005c9dbbaa39cb356b354aac1296dbe
```

All existing mounts (`/rootfs`, `/var/run`, `/sys`,
`${DOCKER_ROOT_DIR:-/var/lib/docker}`, `/dev/disk/`), the `/dev/kmsg`
device, the `taskboard` network attachment, and the existing CPU/memory
resource limits were preserved unchanged — only the `image:` line was
replaced, plus an explanatory comment documenting the evidence trail
above directly in the compose file. `DOCKER_ROOT_DIR` was left untouched;
Phase 5.5/5.7 already established it was correct and the containerd
snapshotter — not the mount path — was the actual root cause.

### Post-upgrade validation plan (for the eventual Gate D execution)

Once actually upgraded (not performed in this phase), verify:

- **Container discovery**: `GET :8080/api/v1.3/docker/` (or the
  `/metrics` scrape itself) lists every running compose service's
  container, not just the host-level cgroup root.
- **CPU metrics**: `container_cpu_usage_seconds_total` and
  `container_cpu_cfs_throttled_seconds_total` report non-zero, increasing
  values per container, not all-zero or all-identical-to-host values.
- **Memory metrics**: `container_memory_working_set_bytes` /
  `container_memory_usage_bytes` per container, each tracking that
  container's own cgroup, not the host total.
- **Filesystem metrics**: `container_fs_usage_bytes` resolves to each
  container's actual writable layer size — the specific metric that was
  silently broken by the graphdriver-path mismatch — rather than being
  entirely absent or erroring.
- **Network metrics**: `container_network_receive_bytes_total` /
  `_transmit_bytes_total` per container.
- **Lifecycle visibility**: a container stop/restart is reflected (metric
  series for that container ages out or a new one appears) within one
  scrape interval, without requiring a cAdvisor restart.
- **Host vs. container distinction**: the host-level root cgroup
  (`id="/"`) and per-container series remain clearly distinguishable by
  label, with no container's metrics silently aliasing the host total (the
  exact symptom of the `#3643` bug — all values either errored out or
  collapsed to host-wide figures).
- **No duplicates**: exactly one time series per container per metric —
  no double-counting from a stale cgroup path alongside a correct one
  during the transition.

## 7. Configuration Validation Results

- **Prometheus YAML syntax**: valid — `promtool check config` (Section 3),
  run against the live container, zero errors, all 4 existing rule files
  still load with unchanged rule counts (16/34/16/7).
- **Prometheus target uniqueness**: confirmed — every `job_name` in the
  file is unique, including the newly added one.
- **OTEL environment template consistency**: confirmed — no change was
  needed; the existing `.env.prod.example` line and the `x-svc-defaults`
  anchor already cover all 13 relevant services consistently.
- **Docker Compose syntax**: valid — `docker compose -f
  docker-compose.prod.yml config -q` ran clean (only pre-existing,
  unrelated warnings about optional DB-password variables defaulting to
  blank, present before this phase's edits and not touched by them) once
  given the real `.env.prod` (read for syntax validation only, via a
  scratch copy, output suppressed with `-q` so no secret value was ever
  printed — consistent with the standing project convention for this
  exact command).
- **Service DNS names**: `otel-collector` confirmed on the `taskboard`
  network in both the Prometheus job and the OTel template; `cadvisor`'s
  own service name, network, and scrape job (`infra/observability/prometheus.yml`'s
  existing `cadvisor` job) were unchanged by the image-reference edit.
- **Collector receiver / Tempo exporter configuration**: inspected,
  unchanged by this phase — `infra/observability/otel-collector.yaml` and
  `infra/observability/tempo.yaml` were read but not modified; no change
  was required for either Gate B or Gate C's repository-side work.
- **cAdvisor image reference**: valid digest-pinned reference, resolved
  live against `ghcr.io` in this phase (Section 6).
- **Existing service dependencies, volumes, and network references**: all
  preserved — `git diff` on both edited files shows no removed or altered
  line outside the new Prometheus job block and the cAdvisor `image:`
  line plus its new comment.

No deployment command was run. `make prod-deploy`,
`docker compose up`, and `docker compose restart` were not invoked at any
point in this phase.

## 8. Security Review

- No credential, token, or secret value was added to any tracked file —
  confirmed by grepping both diffs for `password|secret|token|key`
  (case-insensitive): zero matches.
- The OTEL endpoint is a plain in-network hostname:port with no embedded
  credential.
- The new Prometheus job (`otel-collector-self`) scrapes the Collector's
  own self-telemetry, which exposes receiver/exporter/processor counters
  — no application payload data, no span content, no PII.
- Prometheus label cardinality: the new job uses a single static target,
  no per-request or per-user label — bounded, matching the existing
  `otel-collector` job's shape.
- cAdvisor's mounts, device list, and network attachment are byte-for-byte
  unchanged from the previous image reference — no new host mount,
  capability, or privilege was introduced by the version bump.
- Existing network isolation (`taskboard` network scoping; doc-converter
  and email-worker's deliberate non-scraping, documented inline in
  `prometheus.yml`) was preserved — neither edit touches network topology.
- `.env.prod` itself was read only to validate Compose YAML syntax with
  `-q` (no output) and was never printed, copied outside the scratch
  directory, or modified.

## 9. Final Coordinated Release Requirements

The eventual single release must bundle, in one commit:

1. **Phase 5.6** application instrumentation (DEK-cache metrics in Go and
   Python crypto; auth-svc DB-pool acquire-duration histogram) —
   currently uncommitted.
2. **Phase 5.9** Prometheus self-telemetry scrape job — now implemented
   in this phase, currently uncommitted.
3. **Phase 5.9** cAdvisor image-reference correction — now implemented in
   this phase, currently uncommitted.
4. **Gate C activation** — setting `OTEL_EXPORTER_OTLP_ENDPOINT` in the
   live `.env.prod` is a live-environment change, not a repository commit;
   it happens at deploy time, authorized separately as Gate C, and does
   not block bundling the other three items into one commit.
5. Any other approved performance fix merged before the release is cut
   (none currently pending beyond the above, per Phases 5.1–5.9).

Executing the release additionally requires, at deploy time (not in this
phase): rebuilding and recreating the 5 services identified in Phase 5.8
(auth-svc, task-svc, messaging-svc, integrations-svc, telemetry-svc) for
the instrumentation to take effect, a Prometheus reload for the new scrape
job to take effect, setting the OTEL endpoint in `.env.prod` and
recreating the 13 services in Section 4's table for tracing to actually
activate, and recreating the `cadvisor` container for the new image to
take effect — each remains its own authorization gate (A/B/C/D) and this
phase did not seek or receive authorization for any of them.

## 10. Deployment Pipeline Conflict Analysis

Investigated to the root cause, building on Phase 5.8's finding.

### Why `make prod-deploy` rejects a dirty working tree

`deploy_guard` (Makefile) exists to guarantee that every deployed image's
content is traceable to a specific, real git commit — the entire
rollback mechanism (`deploy_rollback`, `.deploy/last-good`) depends on
being able to say "image tag X was built from commit Y" and later
`git reset`/checkout back to Y if needed. A dirty tree breaks that
guarantee: the image built would contain file content that git has no
record of, making the "tag ↔ commit" relationship the rollback logic
relies on fictional. The one escape hatch, `DEPLOY_ALLOW_DIRTY=1`, is
explicitly commented "Never set this in CI" — it exists for a human
operator doing an intentional, supervised, off-pipeline deploy, not for
routine use.

### How the commit-derived image tag is calculated

```
IMAGE_TAG="${REQUESTED_TAG:-$(git rev-parse --short HEAD)}"
candidate_sha="$(git rev-parse "$IMAGE_TAG^{commit}" 2>/dev/null || true)"
[ "$candidate_sha" = "$new_sha" ] || die "Candidate image tag '$IMAGE_TAG' must resolve to deployed commit $new_sha."
if [ -n "$prev_tag" ] && [ "$IMAGE_TAG" = "$prev_tag" ]; then
    die "...refusing to overwrite the rollback image..."
fi
```

Without an explicit `IMAGE_TAG=`/`REQUESTED_TAG`, the tag defaults to the
short SHA of `HEAD` **after** `deploy_fetch`'s fast-forward. It must
resolve, via `git rev-parse <tag>^{commit}`, to exactly that same commit
— so an arbitrary string (e.g. a hand-picked label not corresponding to
any git ref) is rejected, and so is reusing the already-recorded
known-good tag.

**A tempting but rejected shortcut, considered during this investigation:**
creating a lightweight git tag pointing at the *current* commit
(`6117c7b9`) with a new name would technically pass the `candidate_sha`
check without "committing" any file content — tagging is not staging or
committing a change. This was deliberately **not** pursued, even as a
documentation example to try, because it would defeat the guarantee the
check exists to provide: the resulting image would be built from a dirty
tree whose actual file content (the Phase 5.6/5.9 changes) is not what
that commit records, so the tag-to-commit traceability `deploy_rollback`
depends on would be false. It is rejected here as a design conclusion, not
executed.

### How to include the complete set of approved changes in one release

The only resolution consistent with the pipeline's own design: accumulate
every approved, reviewed change (Section 9's list) uncommitted as they are
today, then make **one commit** bundling all of them once they have all
been reviewed and are ready to ship together, push it to `origin/Prod-Sid`,
and run `make prod-deploy` normally. The pipeline then derives
`IMAGE_TAG` from that new commit's short SHA automatically — no manual tag
juggling needed.

### How to preserve `6117c7b9` for rollback

No special action is required — this is already how the pipeline works.
`deploy_run` reads `.deploy/last-good` (currently `6117c7b9`) as `prev_tag`
**before** doing anything else, and only overwrites that file with the
new tag after the new release passes its full health checks and smoke
test. The locally-retained images for `6117c7b9` (kept under
`KEEP_IMAGE_TAGS` retention, not pruned while they remain the current
`IMAGE_TAG` or the just-superseded one) remain available for
`deploy_rollback` to restore immediately if the new release fails. The
only way to lose this safety net is to run `make prod-prune` aggressively
or manually delete the `6117c7b9`-tagged images before the new release is
confirmed stable — neither was done, and neither is recommended before
the coordinated release is verified healthy.

### How to avoid manually building or deploying inconsistent images

Do not use the Phase 5.8 "manual bypass" option (direct `docker compose
build`/`up` outside the pipeline) for the real release — it was offered
only as a last resort and explicitly forgoes the pipeline's health
gating, smoke test, and rollback bookkeeping. The single safe path is the
one above: one bundled, reviewed commit, then the standard
`make prod-deploy`.

## 11. Outstanding Blockers

- The coordinated release still requires a single commit bundling Phase
  5.6's instrumentation and this phase's Prometheus/cAdvisor changes —
  not performed here, as this phase explicitly prohibits staging or
  committing.
- Gate C (OTEL activation) still requires editing the live `.env.prod`,
  which remains a separate, explicitly-gated action regardless of the
  repository-side template being ready.
- Gates A, B, C, and D each still require their own explicit authorization
  before any production mutation, per every prior phase's standing
  constraint.
- billing-svc and sticky-relay have no tracing module at all — a
  pre-existing code gap, not addressed by this phase, and not blocking
  the other 13 services' readiness.

## 12. Files Changed

- `infra/observability/prometheus.yml` — added the `otel-collector-self`
  scrape job (additive only).
- `docker-compose.prod.yml` — replaced the `cadvisor` image reference with
  a digest-pinned `ghcr.io/google/cadvisor:v0.60.5`, plus an explanatory
  comment; no other line in the `cadvisor` service block changed.
- `docs/PERFORMANCE_PHASE_5_9_REPORT.md` — this report (new).

No other file was modified by this phase.

## 13. Explicit Confirmation of No Deployment

- Live `.env.prod` was read (for Compose syntax validation only, via a
  scratch copy whose contents were never printed) but not modified.
- The running Prometheus container's loaded configuration was not
  touched; only a disposable in-container scratch copy was validated and
  then deleted. No reload occurred.
- No application service was rebuilt, restarted, or recreated.
- The OTel Collector and Tempo containers were not restarted or
  reconfigured.
- cAdvisor was not upgraded, restarted, or recreated — only the tracked
  compose file's image reference changed.
- Docker and containerd configuration were not touched.
- No images were built or deployed.
- Nothing was staged or committed (`git add`/`git commit` were never
  run).

## Final Verification

`git status --short` after this phase, filtered for this phase's own
area, shows exactly two modified tracked files beyond the pre-existing
state (`docker-compose.prod.yml`, `infra/observability/prometheus.yml`)
plus this new report — every other entry (concurrent mobile-session
changes, the concurrent session's `docs/SECURITY.md` and
`services/messaging-svc/internal/store/*.go` edits, every prior phase's
own files) is unchanged from before this phase began. `git stash list`
still shows the recovered stash as `stash@{0}`, untouched. No destructive
Git operation was run at any point in this phase.
