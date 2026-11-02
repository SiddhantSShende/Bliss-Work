# BlissWork Performance Phase 5.2: Diagnose and Restore Tempo Trace Ingestion

**Date:** 2026-11-02
**Scope:** Diagnosis only, plus one controlled, non-production validation. No production code, configuration, or environment was modified.
**Outcome:** Root cause identified and confirmed with a full end-to-end controlled validation. Remediation is a one-line env-var addition to the deployed (not git-tracked) `.env.prod` secrets file, requiring a service restart — **not applied**, per this phase's explicit production-safety constraint. Documented in full in §E/§G and awaiting authorization.

---

## A. Executive Summary

**Original problem:** Tempo contains zero traces despite ~98 req/s of live production traffic, OTel instrumentation confirmed present across every HTTP/Kafka-facing service, and the `otel-collector` Prometheus target reporting `up` (Phase 5 finding).

**Root cause:** Every running application container was checked directly (`docker exec <container> printenv`) and **none of them have `OTEL_EXPORTER_OTLP_ENDPOINT` set** — not messaging-svc, not auth-svc, not task-svc, not notification-svc, not ws-gateway, not graph-gw, not sticky-svc, not telemetry-svc, not integrations-svc, not email-worker, not doc-converter. The variable exists in the git-tracked template `.env.prod.example` (line 734: `OTEL_EXPORTER_OTLP_ENDPOINT=http://otel-collector:4317`), but the real, deployed, git-ignored secrets file this host actually runs from — `.env.prod` — **has no `OTEL` lines at all**. Every service's tracing-init code (`internal/tracing.Init` in Go, `app/tracing.py`/`crypto`-adjacent `tracing.py` in Python, the Node SDK setup in graph-gw) is explicitly written to no-op when this variable is unset — a documented, deliberate graceful-degradation behavior, confirmed in Phase 4 — so every `TracerProvider` in production today is the SDK's default no-op provider. No span has ever been created for real traffic, which is why the OTLP receiver's own span counters on the collector (`otelcol_receiver_accepted_spans`) did not exist as a time series at all before this phase's validation — a counter with zero events recorded, confirming zero spans were ever received, consistent across the collector's full ~34-day uptime.

This is not a Collector, Tempo, network, or sampling problem. The pipeline downstream of the application is fully functional — verified in §F by sending one real OTLP trace from outside the application code and watching it flow through the collector and into Tempo, retrievable by trace ID with correct parent-child span continuity.

**Remediation:** Add `OTEL_EXPORTER_OTLP_ENDPOINT=http://otel-collector:4317` to the live `.env.prod` file and restart (or recreate) every application service so it picks up the new environment variable. This is a production environment-variable change requiring a restart — **not performed this phase**, per the brief's explicit constraint. Documented exactly, below, pending authorization.

**Final tracing status:** Unchanged in production (still fully no-op) at the end of this phase. The pipeline has been proven end-to-end functional via a controlled, non-production validation probe; the only missing piece is the one environment variable in the deployed secrets file.

---

## B. Pipeline Architecture

```
Application process (Go/Python/Node)
  → tracing.Init() / app/tracing.py / Node SDK setup
      — GATED on OTEL_EXPORTER_OTLP_ENDPOINT being set
      — if unset: no-op TracerProvider installed, otel.GetTracerProvider()
        returns a provider whose spans are discarded with ~zero cost
      — if set: real TracerProvider + OTLP/gRPC exporter + BatchSpanProcessor
  → [if real] Span created (otelhttp middleware, Kafka producer/consumer
     spans, messaging-svc's pgx.QueryTracer from Phase 4, etc.)
  → [if real] BatchSpanProcessor buffers, exports via OTLP/gRPC
  → otel-collector:4317 (OTLP receiver, both grpc :4317 and http :4318 configured)
  → processors: memory_limiter (200 MiB absolute cap) → batch
  → exporters: otlp/tempo (OTLP/gRPC, insecure, endpoint tempo:4317)
  → Tempo distributor (OTLP receiver, grpc :4317) → ingester → local filesystem
     storage (/var/tempo/traces, WAL at /var/tempo/wal)
  → Tempo query API (GET /api/traces/{traceID}, GET /api/search) on :3200
     (not published to the host; reachable only from inside the Docker network)
```

Both `infra/observability/otel-collector.yaml` and `infra/observability/tempo.yaml` were read in full. Ports and protocols match exactly: the collector's `otlp/tempo` exporter targets `tempo:4317` with `tls.insecure: true`; Tempo's distributor listens for OTLP/gRPC on `0.0.0.0:4317`. Confirmed these two files have not changed since 2026-08-25/2026-08-13 respectively (`git log --follow`), i.e., long before the collector container's own 2026-09-29 start time — unlike Prometheus's previously-documented stale-config problem, the *collector's* live config is not stale relative to git; it was already correct when the container started and remains correct now (independently confirmed by copying the live file out of the running container via `docker cp` and comparing to `infra/observability/otel-collector.yaml`: identical).

---

## C. Service-Level Findings

| Service | Span Generation | Exporter | Sampling | Export Status |
|---|---|---|---|---|
| messaging-svc | Code present (otelhttp middleware, Kafka producer/consumer spans, pgx.QueryTracer from Phase 4) | Code present (`internal/tracing.Init`, OTLP/gRPC) | SDK default (`ParentBased(AlwaysOn)`) — would sample 100% if active | **No-op** — `OTEL_EXPORTER_OTLP_ENDPOINT` unset in the running container |
| auth-svc | Code present (`app/tracing.py`, FastAPI/SQLAlchemy/httpx/asyncpg instrumentors) | Code present (OTLP/gRPC) | SDK default | **No-op** — unset |
| task-svc | Code present (same shared pattern) | Code present | SDK default | **No-op** — unset |
| notification-svc | Code present | Code present | SDK default | **No-op** — unset |
| ws-gateway | Code present (HTTP control-plane routes; WS upgrade path has the documented hijack caveat from Phase 4) | Code present | SDK default | **No-op** — unset |
| graph-gw (Node.js) | Code present (`@opentelemetry/sdk-node`, `instrumentation-http`) | Code present (OTLP/gRPC exporter) | SDK default | **No-op** — unset |
| telemetry-svc | Code present | Code present | SDK default | **No-op** — unset |
| integrations-svc | Code present | Code present | SDK default | **No-op** — unset |
| sticky-svc | Code present | Code present | SDK default | **No-op** — unset |
| email-worker | Code present | Code present | SDK default | **No-op** — unset |
| doc-converter | Code present | Code present | SDK default | **No-op** — unset |
| sticky-relay (Go) | **No tracing code exists at all** (confirmed — no file matching `*trac*` anywhere in `services/sticky-relay`) | N/A | N/A | Not instrumented (pre-existing gap, unrelated to this phase's root cause) |
| region-bridge | **No tracing code exists at all**; also not currently running in this deployment (`docker ps` shows no container) | N/A | N/A | Not instrumented, not deployed |
| billing-svc | Not currently running in this deployment (`docker ps` shows no container) | — | — | Cannot export (not running) |

Every service that HAS tracing code behaves identically: fully correct instrumentation, zero live effect, because the single shared gate (`OTEL_EXPORTER_OTLP_ENDPOINT` unset) is false everywhere at once. This is consistent with Phase 4's own code reading (tracing is comprehensive) and Phase 5's own observation (zero traces, despite that code) — Phase 5.2 closes the gap between those two facts.

---

## D. Root Cause Analysis — Exactly Where Traces Were Lost

Traces are lost **before they are ever created** — at the very first gate in the pipeline, inside each application process, not anywhere downstream.

Evidence chain, in the order it was gathered:

1. **Collector health is not evidence of ingestion.** The brief's own instruction ("do not treat a healthy container or HTTP health endpoint as proof") was followed: Prometheus's `otel-collector` target being `up` only means the container's `/metrics` HTTP port answers — Phase 5 already established this doesn't mean spans are flowing.

2. **Phase 5 could not see the collector's own ingestion counters because Prometheus scrapes the wrong port for them.** `infra/observability/prometheus.yml`'s `otel-collector` job targets port `8889` — but that port is the collector's **application-metrics-pipeline Prometheus exporter** (`exporters.prometheus.endpoint: 0.0.0.0:8889` in `otel-collector.yaml`, carrying whatever metrics services push through the `metrics` pipeline), not the collector's **own internal self-telemetry**, which this otelcol-contrib build exposes on its default port `8888` instead. Querying `:8888/metrics` directly (via a one-off container attached to the same Docker network, not touching any application container) surfaced `otelcol_receiver_accepted_spans`, `otelcol_exporter_sent_spans`, etc. — metrics that simply don't exist as a label combination until the collector has processed at least one event of that type. None existed before this phase's validation probe, confirming zero spans had ever reached the collector in its ~34-day (2.94×10⁶ second) uptime. This is itself a secondary, independent finding: **Prometheus is monitoring the wrong collector port for self-observability** (not a cause of the missing-traces problem, but it's why Phase 5 couldn't see evidence of the problem's exact shape from Prometheus alone).

3. **Every running application container was checked directly for the one environment variable every tracing-init code path gates on.** `docker exec <container> printenv | grep -i OTEL` returned **empty** for messaging-svc, auth-svc, task-svc, notification-svc, ws-gateway, and graph-gw (the services with HTTP/Kafka traffic Phase 4 confirmed are instrumented), and the same empty result for sticky-svc, telemetry-svc, integrations-svc, email-worker, and doc-converter. messaging-svc's container had in fact been restarted very recently (`StartedAt: 2026-11-02T04:49:22Z` — today, not stale since September) and **still** has no `OTEL_*` variable, which rules out "just needs a restart to pick up an already-correct config" (the pattern behind Prometheus's and cAdvisor's earlier-documented staleness) — this is a genuinely missing value in the file the restart read from.

4. **The deployed `.env.prod` (not the git-tracked `.env.prod.example`) was checked directly and confirmed to have zero `OTEL`-prefixed lines.** `.env.prod.example` has had `OTEL_EXPORTER_OTLP_ENDPOINT=http://otel-collector:4317` since at least Phase 4's reading of it. The live, git-ignored `.env.prod` (last modified 2026-10-30, per its own mtime) was never updated to carry this line forward — a template/deployed-secrets drift, not a code or infrastructure defect. Every service's `env_file:` directive (`docker-compose.prod.yml`'s `x-svc-defaults`) points at `.env.prod`, confirmed by reading the compose file directly; there is no `environment:` override anywhere that would supply the variable a different way.

5. **The downstream pipeline was independently proven fully functional** by sending one real trace from outside any application container (§F) — ruling out every other candidate from the brief's Phase 2–7 checklist (collector receiver/processor/exporter config, Tempo distributor/ingester/storage config, Docker network/DNS/port/TLS) as a contributing cause.

**Conclusion: the trace pipeline itself has no defect. The only broken link is that no application process has ever had the one environment variable that turns its already-correct tracing code on.**

---

## E. Changes Implemented

**None, by design.** The brief's "Production safety" section is explicit: if a correction requires a restart or deployment, identify it, document it, validate in a controlled environment, and stop for authorization. That is exactly what this phase did. No file was edited; no container was restarted; no production environment variable was changed.

What was created (both outside the repository, already removed):

- A disposable one-off Docker container (`python:3.12-slim`, removed immediately after use) attached to the existing `task-board-prod_taskboard` network, running a short validation script (`/home/ubuntu/scratch_phase52/test_trace.py`, deleted after use) that generated and exported exactly one test trace via the real OTLP/gRPC path. No application container, image, or compose service was created or modified. No production traffic was generated — this was a single synthetic trace from a standalone probe, not real request traffic.

---

## F. Validation

A single, clearly identifiable controlled trace was generated and tracked through the entire pipeline:

- **Service name:** `phase5-2-validation-probe` (chosen to be unmistakably a test artifact, never a real service name)
- **Spans:** `validation.http.request` (root, `SPAN_KIND_SERVER`) → `validation.db.query` (child, `SPAN_KIND_CLIENT`)
- **Test trace ID:** `3aa3a12b262b47d54729f3465b2a9322`

**Collector acceptance evidence** (read from the collector's own `:8888/metrics` self-telemetry immediately after sending the trace):
```
otelcol_receiver_accepted_spans{receiver="otlp",transport="grpc"} 2
otelcol_receiver_refused_spans{receiver="otlp",transport="grpc"} 0
otelcol_processor_accepted_spans{processor="memory_limiter"} 2
otelcol_exporter_sent_spans{exporter="otlp/tempo"} 2
otelcol_exporter_send_failed_spans{exporter="otlp/tempo"} 0
otelcol_exporter_queue_size{exporter="otlp/tempo",data_type="traces"} 0
```
2 spans in, 2 spans out, 0 refused, 0 failed, queue drained to 0 — a clean pass through every collector stage.

**Tempo ingestion and retrieval evidence** (`GET /api/traces/3aa3a12b262b47d54729f3465b2a9322` against the Tempo container's own query API, read-only, via the same `docker exec wget` technique Phase 4 used against this same container):
```json
{
  "batches": [{
    "resource": {"attributes": [
      {"key": "service.name", "value": {"stringValue": "phase5-2-validation-probe"}}, ...
    ]},
    "scopeSpans": [{"scope": {"name": "phase5.2.validation"}, "spans": [
      {"name": "validation.db.query", "spanId": "0rxImV03u3I=", "parentSpanId": "8Looany+qO8=", "kind": "SPAN_KIND_CLIENT"},
      {"name": "validation.http.request", "spanId": "8Looany+qO8=", "parentSpanId": null, "kind": "SPAN_KIND_SERVER"}
    ]}]
  }]
}
```

**Span continuity:** the child span's `parentSpanId` (`8Looany+qO8=`) exactly matches the root span's own `spanId` — correct parent-child linkage preserved end-to-end through the collector's batch processor and Tempo's storage.

**Sampling behavior:** no sampler was configured in the probe (SDK default, `ParentBased(AlwaysOn)`), and both spans were accepted, exported, and stored — consistent with the brief's own earlier finding that no service anywhere configures an explicit sampler, and confirming that default behavior does not drop anything (ruling out "generated but not sampled" from Phase 4's checklist).

**What this validation rules out, explicitly, per the brief's Phase 2–7 checklist:**
- Receiver/exporter/pipeline misconfiguration in the collector — ruled out (spans flowed through cleanly).
- OTLP protocol/port mismatch between collector and Tempo — ruled out (same trace ID retrieved from Tempo).
- Docker network/DNS resolution between collector and Tempo, or between a client and the collector — ruled out (the probe itself is proof of reachability, and the collector's own export succeeded).
- Tempo storage/ingester health — ruled out (trace was stored and is retrievable).
- Sampling dropping spans — ruled out (default sampler passed both spans).
- Batch-queue overflow or export failures — ruled out (`send_failed_spans=0`, queue drained).

**What this validation does NOT rule out / does not test:** OTLP/HTTP (only gRPC was exercised, matching every BlissWork service's actual exporter configuration confirmed in Phase 4 — not a gap, since no service uses OTLP/HTTP); Kafka span propagation specifically (not exercised by this probe; Phase 4 already confirmed the code is correct, and there is no reason to believe Kafka spans would behave differently from HTTP spans once the same root-cause env var is fixed, since both funnel through the same `otel.Tracer`/exporter/collector path).

---

## G. Remaining Issues

1. **The fix itself is not applied.** `OTEL_EXPORTER_OTLP_ENDPOINT=http://otel-collector:4317` needs to be added to the live `.env.prod` on this host, and every application service (messaging-svc, auth-svc, task-svc, notification-svc, ws-gateway, graph-gw, sticky-svc, telemetry-svc, integrations-svc, email-worker, doc-converter) needs to be restarted or recreated to pick it up. **This requires explicit authorization** per this phase's constraints — stopping here rather than applying it.
2. **Prometheus is scraping the wrong collector port for self-telemetry** (`:8889` instead of `:8888`) — a monitoring-visibility gap, not a cause of the original problem, but worth fixing in the same pass as the env var so future phases can see collector health directly from Prometheus instead of needing a one-off probe like this phase's. Not applied — it's a `prometheus.yml` change plus a reload, same authorization boundary as item 1.
3. **sticky-relay and region-bridge have no tracing code at all** (Phase 3/4's pre-existing finding, re-confirmed, unrelated to this phase's root cause — fixing the env var will not give these two services any tracing, since they were never instrumented in the first place).
4. **billing-svc and region-bridge are not currently running** in this deployment at all — cannot be validated post-fix until/unless they're deployed.
5. **No sampling policy is configured anywhere** (Phase 4/5's standing finding) — once the env var fix lands, every service will trace at 100% by default. This phase's validation probe used the default sampler deliberately to prove the pipeline works unsampled; it does NOT recommend leaving production at 100% sampling indefinitely (see §H).
6. **Kafka-path tracing was not independently re-validated end-to-end this phase** (only HTTP-shaped spans were sent through the real pipeline) — low-risk given shared code paths, but not proven with a live Kafka producer/consumer span in this phase.

---

## H. Performance Impact

- **Of this phase's diagnosis work:** negligible and transient. One disposable container sent exactly 2 spans through the already-idle collector/Tempo pipeline (which has been receiving zero traffic for 34 days) and was removed immediately after. No measurable load was added to any production service; no application container was touched, restarted, or had traffic routed to it.
- **Of the eventual fix (once authorized and applied):** this phase cannot measure real production tracing overhead, because the fix was not applied. What can be stated from Phase 4's code reading plus this phase's pipeline validation:
  - Every service's tracing code was already written to run with `BatchSpanProcessor` (asynchronous, batched export — not a per-request blocking call) and a lazy/non-blocking OTLP exporter dial, so turning tracing on should not add synchronous latency to request handling.
  - The collector's own `memory_limiter` (200 MiB absolute cap) and the default 100% sampling mean the **first** real load test after the fix lands should specifically watch `otelcol_processor_dropped_spans` / `otelcol_exporter_queue_size` for signs of the collector falling behind real production traffic (~98 req/s across the stack, multiplied by however many spans each request generates — e.g., messaging-svc alone would add one DB-query span per `pgx` call per Phase 4's change, on top of the HTTP/Kafka spans already wired).
  - Given the above, and given this phase's own instruction not to enable 100% sampling "simply to demonstrate successful ingestion" (which is why the validation in §F used exactly 2 synthetic spans, not a sustained flood), the responsible rollout sequence once authorized is: apply the env var in a maintenance window → watch collector/Tempo resource metrics and `otelcol_exporter_send_failed_spans` for a period under real traffic → only then consider whether a lower sampling rate is warranted before leaving it running long-term. This sequencing is a recommendation for whoever applies the fix, not something this phase executed.

---

## Files Changed This Phase

None in the repository. `git status --short` at the end of this phase shows exactly the same files as at the start (Phase 1–5.1's own artifacts, plus unrelated concurrent-session work in `apps/mobile`/`packages/shared`/messaging-svc, all untouched by this phase). The recovered stash from Phase 5.1 (`stash@{0}: recovered: WIP on Prod-Sid: 6117c7b9 ...`) remains present and was not touched.

```
?? docs/PERFORMANCE_PHASE_5_2_REPORT.md
```
is the only new file.

## Testing

No application code was changed, so no test suite applies to this phase's work. The "test" performed was the controlled OTLP validation probe described in §F, which is not a unit/integration test but the diagnostic validation the brief's Phase 8 explicitly calls for.

---

**Stopping here per the phase brief's explicit instruction, and per the Production Safety section: the identified fix (one env var + a service restart) is documented above and awaits explicit authorization. Not starting Phase 5.3 or Phase 5.4.**
