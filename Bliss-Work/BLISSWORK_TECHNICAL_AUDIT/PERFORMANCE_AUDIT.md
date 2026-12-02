# Performance audit

## Findings

| ID | Severity | Status | Evidence and required verification |
|---|---|---|---|
| PERF-01 | Medium | CONFIRMED | Web uses Vite plus shared React and many lazy route modules. Dependencies include ExcelJS, LiveKit, Framer Motion, i18n, QR code, and rich media. Analyze production chunks and route waterfalls with a browser build. |
| PERF-02 | Medium | CONFIRMED | Caddy enables zstd/gzip (`infra/caddy/Caddyfile:118-120`), but deployed compression/cache behavior was not measured. Check content encoding, cache-control, immutable assets, and HTML caching. |
| PERF-03 | Medium | LIKELY | Caddy dynamic DNS upstreams use passive failure handling rather than active probes (`Caddyfile:52-71`), which can send a small number of requests to a wedged replica. Validate with controlled health failure. |
| PERF-04 | Medium | NOT VERIFIED | LCP, INP, CLS, long tasks, memory, network waterfalls, backend p95/p99, database latency, Redis latency, and Kafka lag were not measured. |
| PERF-05 | Medium | POTENTIAL | Query patterns include organization-scoped, event-ordered, paginated, and locking operations across Python/Rust code. Index adequacy needs `EXPLAIN` against representative schema/data; no database was touched. |
| PERF-06 | Low | NOT VERIFIED | Docker CPU/memory limits, startup time, connection pool saturation, and media processing throughput require running infrastructure. |

## Core Web Vitals position

No field or lab values are claimed. Source risk is highest around CSR first render, rich shared bundle dependencies, media/call surfaces, and route chunk loading. Measure separate public pages and authenticated application journeys.
