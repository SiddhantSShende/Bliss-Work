# sticky-relay (Rust)

The delivery watchdog: sweeps sticky-svc for pins nobody confirmed receiving and publishes one `sticky.refresh` nudge per person to Kafka (`task.events.v1`). Port of `services/sticky-relay` (Go); same environment variables, metric names, log lines and wire formats.

Migration report, evidence and the written-down differences: [`docs/migration/rust/sticky-relay-migration.md`](../../docs/migration/rust/sticky-relay-migration.md).

```
sticky-relay               run the watchdog
sticky-relay healthcheck   exit 0 iff GET /healthz on 127.0.0.1:$METRICS_PORT is a 200 (the image has no wget)
```

| Variable | Default | Notes |
|---|---|---|
| `STICKY_INTERNAL_TOKEN` | required | sent as `X-Internal-Token`; the service refuses to start without it |
| `STICKY_INTERNAL_BASE` | `http://sticky-svc:8008` | |
| `KAFKA_BROKERS` | `kafka:9092` | comma separated |
| `KAFKA_SECURITY_PROTOCOL`, `KAFKA_SASL_*`, `KAFKA_SSL_CA_LOCATION` | plaintext | see `bliss-kafka` |
| `SWEEP_INTERVAL_S` / `STALE_AFTER_S` | 60 / 300 | whole seconds, `> 0`, otherwise the default |
| `SWEEP_BATCH_LIMIT` | 100 | capped at 500 (sticky-svc rejects more) |
| `DRY_RUN` | false | only the exact string `true`; logs what would be sent, publishes nothing |
| `METRICS_PORT` | 8010 | `/healthz`, `/metrics` |
| `LOG_LEVEL` | info | Go slog levels (`debug`, `info`, `warn`, `error`, `INFO+2`) |

```
tools/dev/cargo.sh test -p sticky-relay                                  # 33 tests (parity vs real Go goldens, sweep loop)
sticky-relay/tests/gen_relay_goldens.sh                                  # regenerate the goldens from the real legacy packages
sticky-relay/tests/parity/run-system-parity.sh                           # old vs new, real Kafka (SCENARIO=outage for the outage run)
docker build -f rust-services/sticky-relay/Dockerfile -t bliss/sticky-relay-rust:dev .   # from the project root
```
