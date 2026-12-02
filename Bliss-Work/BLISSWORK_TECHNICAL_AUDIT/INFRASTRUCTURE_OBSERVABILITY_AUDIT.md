# Infrastructure and observability audit

## Observed controls

Docker Compose production/staging definitions, Caddy edge/WAF variants, Jenkins release pipeline, immutable image/rollback logic, health/readiness checks, PostgreSQL/Redis/Kafka, Prometheus, Alertmanager, Grafana, Loki, Tempo, service metrics, backup/restore scripts, and systemd scheduled jobs are present.

## Findings

| ID | Severity | Status | Evidence / verification |
|---|---|---|---|
| INFRA-01 | Medium | CONFIRMED | Caddy dynamic upstreams use passive failures and compose healthchecks rather than active edge probes (`infra/caddy/Caddyfile:52-71`). Test replica failure and recovery. |
| INFRA-02 | Medium | CONFIRMED | Observability stack and alert rule files exist, including security, gateway, billing and event-pipeline rules. Alert delivery and cardinality were not exercised. |
| INFRA-03 | High | NOT VERIFIED | Backup restore, media backup, offsite copy, RPO/RTO, and disaster recovery require an isolated restore run. No production data was accessed. |
| INFRA-04 | Medium | CONFIRMED | Jenkins gates image scanning, registry verification, health/smoke checks and rollback (`Jenkinsfile:250-280`, `:988-1050`). A successful pipeline run was not available. |
| INFRA-05 | Medium | LIKELY | Multiple Caddy files describe materially different topologies (`Caddyfile`, `.internal`, `.waf`). Deployment mount selection is a release-critical configuration invariant. Verify deployed checksum and route probe matrix. |
| INFRA-06 | Low | NOT VERIFIED | Container resource limits, startup/shutdown behavior, log retention, trace sampling, and metric label cardinality need runtime inspection. |
