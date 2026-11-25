# rust-services

The Rust implementation of the BlissWork backend, migrated **service by service** from `../services/` (Go and Python). One independent microservice per directory, same names, same contracts. The legacy implementations stay in `../services/` untouched and remain the behavioural reference until each Rust service has earned its replacement with evidence.

Status of every service: [`../docs/migration/rust/MIGRATION_STATUS.md`](../docs/migration/rust/MIGRATION_STATUS.md). Design: [`../docs/architecture/rust-target/`](../docs/architecture/rust-target/).

```
rust-services/
  Cargo.toml  Cargo.lock  rust-toolchain.toml  rustfmt.toml  clippy.toml  deny.toml
  crates/
    bliss-crypto/       at-rest encryption, byte-compatible with Python and Go (README, interop tests)
    bliss-db/           Postgres + fail-closed RLS tenant context + migration runner (README)
  doc-converter/        a service (its own Dockerfile, tests, parity corpus, deploy overlay)
  tools/
    response-diff/      compare two recorded HTTP exchanges under justified rules
    golden-capture/     capture a running service's real behaviour (raw HTTP/1.1)
    parity-runner/      same scenario -> legacy and Rust -> diff -> report
    loadgen/            closed-loop load for like-for-like old/new measurements
    dev/cargo.sh        run cargo inside the pinned toolchain container
  docker/toolchain.Dockerfile
```

## Working here

Nothing is installed on the host: every cargo command runs in the pinned toolchain image (resource-capped, so it cannot starve co-located services).

```bash
docker build -f docker/toolchain.Dockerfile -t bliss-rust-toolchain:1.100.0 docker   # once
tools/dev/cargo.sh test --workspace
tools/dev/cargo.sh fmt --all --check
tools/dev/cargo.sh clippy --workspace --all-targets -- -D warnings
BLISS_RUN='cargo deny check' tools/dev/cargo.sh
BLISS_RUN='cargo audit'      tools/dev/cargo.sh
```

## The rules this workspace follows

- **Behavioural equivalence is proven, not assumed.** Each service ships a parity corpus of scenarios run against the legacy service and the Rust service; every relaxation of "byte-identical" is a rule with a mandatory written reason and appears in the report. See `doc-converter/tests/parity/`.
- **No placeholders.** No stub routes, fake health checks, mock integrations or empty crates. A shared crate is created when a service needs it, with real code and tests.
- **Security tooling gates the build.** `cargo clippy -D warnings`, `cargo deny`, `cargo audit`; `unsafe` is forbidden workspace-wide; `unwrap`/`expect`/`panic` are denied outside tests.
- **Parity runs only against isolated stacks.** Never point `golden-capture` or `parity-runner` at a production URL with a mutating scenario.
