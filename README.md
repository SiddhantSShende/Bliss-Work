# BlissWork

BlissWork is an enterprise communication and collaboration platform: real-time messaging and channels, task assignment (with desktop sticky widgets), calls and meetings, member activity analytics, subscription billing (via AEIV; donations are not supported), and integrations with external platforms such as Slack and Teams.

## Repository layout

- **[Bliss-Work](./Bliss-Work/)** — the application monorepo: microservices (Go, Python/FastAPI, PostgreSQL, Kafka, Redis; an in-progress Rust port in `rust-services/`), a shared React codebase that powers the browser web app and the Electron desktop app, and a React Native mobile app.
- The public marketing website (`Bliss-Website/`) is **not part of this checkout**; it was removed in commit `ccc75ab8` and is recoverable from git history.

## Getting started

- Local development, service ports and repository layout: [Bliss-Work/README.md](./Bliss-Work/README.md)
- Documentation index (architecture, deployment, operations, security, Rust migration, billing, performance) and the documentation standards: [Bliss-Work/docs/README.md](./Bliss-Work/docs/README.md)
- What is verified, blocked or unresolved right now: [Bliss-Work/docs/ENGINEERING_STATUS.md](./Bliss-Work/docs/ENGINEERING_STATUS.md)

**Last verified:** 2026-12-30 against the git history and tree: `Bliss-Website/` is absent from HEAD and was deleted in commit `ccc75ab8`; the linked documents exist.
