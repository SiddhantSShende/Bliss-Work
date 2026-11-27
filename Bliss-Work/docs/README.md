# BlissWork documentation index

Start with [`../README.md`](../README.md) (what BlissWork is, repository layout, local development). This index lists the
rest, grouped by what you are trying to do. Documents here are **point-in-time** unless noted: before acting on a
"not deployed" or "not applied" statement, check the real state (`docker ps`, `git log`, the live `.env.prod`).
One authoritative document per subject; rules for adding, updating and retiring documents are in [DOCUMENTATION_STANDARDS.md](DOCUMENTATION_STANDARDS.md).

Documentation also lives beside the code it describes — see [Per-component docs](#per-component-docs).

## By subject — the authoritative document

| Subject | Document |
|---|---|
| Project overview, local development | [`../README.md`](../README.md) |
| User manual · feature inventory | [USER_MANUAL.md](USER_MANUAL.md) · [FEATURE_INVENTORY.md](FEATURE_INVENTORY.md) |
| System / service architecture | [architecture/SERVICE_ARCHITECTURE.md](architecture/SERVICE_ARCHITECTURE.md) (+ [`../INFRASTRUCTURE.md`](../INFRASTRUCTURE.md) for the scaling roadmap) |
| Authentication, authorization, sessions | [architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md](architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md) |
| WebSocket / real-time | [architecture/WEBSOCKET_ARCHITECTURE.md](architecture/WEBSOCKET_ARCHITECTURE.md) · rollout: [WEBSOCKET_DEPLOYMENT_RUNBOOK.md](WEBSOCKET_DEPLOYMENT_RUNBOOK.md) |
| Redis and scalability | [architecture/REDIS_AND_SCALABILITY.md](architecture/REDIS_AND_SCALABILITY.md) |
| Frontend loading and navigation | [architecture/FRONTEND_LOADING_AND_NAVIGATION.md](architecture/FRONTEND_LOADING_AND_NAVIGATION.md) |
| Security · threat model · compliance | [SECURITY.md](SECURITY.md) · [THREAT_MODEL.md](THREAT_MODEL.md) · [COMPLIANCE.md](COMPLIANCE.md) |
| Privacy / telemetry | [TELEMETRY.md](TELEMETRY.md) (the former `CURSOR_PRIMARY_TELEMETRY_*` reports are merged into it as [Merged record sections](TELEMETRY.md#merged-record-cursor-primary-activity-measurement)) |
| Cryptographic keys and secrets | [KEY-ROTATION.md](KEY-ROTATION.md) |
| Deployment and infrastructure | [operations/DEPLOYMENT_AND_INFRASTRUCTURE.md](operations/DEPLOYMENT_AND_INFRASTRUCTURE.md) → [DEPLOY.md](DEPLOY.md), [OPERATIONS.md](OPERATIONS.md) |
| Backup and recovery | [BACKUPS.md](BACKUPS.md) |
| Monitoring and alerting | [OBSERVABILITY-ALERTS.md](OBSERVABILITY-ALERTS.md) |
| Troubleshooting | *Troubleshooting* sections of [DEPLOY.md](DEPLOY.md) and [OPERATIONS.md](OPERATIONS.md); user-facing: [USER_MANUAL.md](USER_MANUAL.md) §7 |
| Desktop release | [DESKTOP_RELEASE.md](DESKTOP_RELEASE.md) (+ [Code-signing & notarization — BlissWork desktop](DESKTOP_RELEASE.md#merged-record-code-signing--notarization--blisswork-desktop)) |
| Mobile build and run | [`../apps/mobile/README.md`](../apps/mobile/README.md) |
| macOS release decision | [macos/MACOS_RELEASE_DECISION.md](macos/MACOS_RELEASE_DECISION.md) |
| Performance remediation status | [PERFORMANCE_REMEDIATION_STATUS.md](PERFORMANCE_REMEDIATION_STATUS.md) |
| Internationalization | [I18N.md](I18N.md) |
| Documentation standards | [DOCUMENTATION_STANDARDS.md](DOCUMENTATION_STANDARDS.md) |

*No document exists, deliberately, for database architecture, cryptography design or desktop-application architecture: there is no verified material to consolidate (the relevant facts are in the authentication, security, key-rotation and desktop-release documents).*

## Deploy and operate

| Doc | Covers |
|---|---|
| [operations/DEPLOYMENT_AND_INFRASTRUCTURE.md](operations/DEPLOYMENT_AND_INFRASTRUCTURE.md) | **Start here:** map of every deploy/release surface (backend+web, web only, marketing site, desktop, mobile), prerequisites, verification, rollback, and the discrepancies found |
| [deployment/meeting-reconciliation-deploy.md](deployment/meeting-reconciliation-deploy.md) | Go messaging-svc meeting participant reconciliation and migration 0049 rollout, snapshot gate, verification, and rollback |
| [deployment/dual-domain-cicd.md](deployment/dual-domain-cicd.md) | One release on both domains (`app.blissworknetwork.com`, `communication.rnrtechs.com`): `release-build` / `release-sync`, targets file, image strategy. Siblings: `-operations`, `-rollback`, `-verification`; start with `-deployment-audit` (facts, risks, open actions) |
| [DEPLOY.md](DEPLOY.md) | CI/CD pipeline, required secrets, manual deploy and rollback (`make prod-deploy`), troubleshooting and the 2026-11-02 rollback incident record |
| [OPERATIONS.md](OPERATIONS.md) | Operations runbook (secrets, TLS, WAF rollout, Kafka/Redis in-transit encryption) |
| [DESKTOP_RELEASE.md](DESKTOP_RELEASE.md) | Manual, Makefile-driven desktop release (build, publish, verify); user install steps; branding assets; desktop main-process follow-ups |
| [BACKUPS.md](BACKUPS.md) | Backups and point-in-time recovery; see also [Activating WAL archiving / PITR (A7) — prepared, not yet applied](BACKUPS.md#merged-record-activating-wal-archiving--pitr-a7--prepared-not-yet-applied) |
| [KEY-ROTATION.md](KEY-ROTATION.md) | Key and secret rotation runbook, including generating the ws-gateway push signing keys |
| [OBSERVABILITY-ALERTS.md](OBSERVABILITY-ALERTS.md) | Security and reliability alert rules (the 67 in tracked rule files documented; only 32 rules are loaded in production — see the activation status in that document) |
| [WEBSOCKET_DEPLOYMENT_RUNBOOK.md](WEBSOCKET_DEPLOYMENT_RUNBOOK.md) | WebSocket rollout procedure (written 2026-10-23; the code has been in production since 2026-11-03 but there is no record the runbook was followed, and the new alerts are not loaded — see the observed state in the deployment map §5.1) |
| [CROSS-REGION.md](CROSS-REGION.md) | Cross-region event replication |
| [RECORDING.md](RECORDING.md) | Call recording |
| [`../INFRASTRUCTURE.md`](../INFRASTRUCTURE.md) | Infrastructure roadmap for running at scale (point-in-time) |
| [`../infra/systemd/README.md`](../infra/systemd/README.md) | systemd units on the production host |

## Architecture

Authoritative, current-state documents live in [`architecture/`](architecture/). Each separates implemented/verified from proposed, rejected and deferred, and says what was *not* measured.

| Doc | Covers |
|---|---|
| [architecture/SERVICE_ARCHITECTURE.md](architecture/SERVICE_ARCHITECTURE.md) | Service inventory, communication, request lifecycle and critical paths; the GraphQL gateway (`graph-gw`) |
| [architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md](architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md) | Tokens, origin guard, session rotation/reuse, client refresh behaviour, authorization and RLS, TOTP MFA |
| [architecture/FRONTEND_LOADING_AND_NAVIGATION.md](architecture/FRONTEND_LOADING_AND_NAVIGATION.md) | Route loading, chunk failures, API retry policy, connection state, the ~15 s module-switch investigation and the **pending macOS validation** |
| [architecture/WEBSOCKET_ARCHITECTURE.md](architecture/WEBSOCKET_ARCHITECTURE.md) | Real-time path, delivery semantics, finding register F-01…F-26 with status, SLOs, deployment conditions, residual risks |
| [architecture/REDIS_AND_SCALABILITY.md](architecture/REDIS_AND_SCALABILITY.md) | Redis today (config, consumers, fail-open/closed), the 40K-user capacity model (modelled, not measured end to end), replay record, alerts, the `RedisRejectingWrites` defect |
| [REDIS-REPLAY-RECORD-OPTIMIZATION.md](REDIS-REPLAY-RECORD-OPTIMIZATION.md) | Replay record design — implemented; sections H/R/S are cited from source and normative |
| [API-LAZY-LOADING-AUDIT.md](API-LAZY-LOADING-AUDIT.md) | Which API data loads lazily/on demand, per service (cited from code) |
| [SEARCH-DECISION.md](SEARCH-DECISION.md) | Why search and per-org envelope encryption trade off the way they do |
| [I18N.md](I18N.md) | UI localization: catalogs, gates, how to add text; per-language term glossaries |

### WebSocket remediation phases 1–4 (retired)

The remediation phases 1–4 are retired. The design, replay protocol, parking/redrive lifecycle, control-frame limits, residual risks and procedures live in [architecture/WEBSOCKET_ARCHITECTURE.md](architecture/WEBSOCKET_ARCHITECTURE.md) (§1.7–§1.9, §5) and [WEBSOCKET_DEPLOYMENT_RUNBOOK.md](WEBSOCKET_DEPLOYMENT_RUNBOOK.md) (§10). The staging checklist is the runbook §8. The retired reports are recoverable with `git show 8e2fe50a:Bliss-Work/docs/<FILE>`.

## Security, privacy and compliance

| Doc | Covers |
|---|---|
| [SECURITY.md](SECURITY.md) | Security architecture and data protection |
| [THREAT_MODEL.md](THREAT_MODEL.md) | STRIDE threat model per trust boundary |
| [TELEMETRY.md](TELEMETRY.md) | Privacy and data handling for the member activity record: what is collected, retention, nightly jobs |
| [Cursor-primary activity measurement](TELEMETRY.md#merged-record-cursor-primary-activity-measurement) | Cursor-primary activity measurement — implementation, Phase 8 report and validation report, merged into `TELEMETRY.md` on 2026-11-26 (the files were tracked in git at `3d28c0ce`) |
| [COMPLIANCE.md](COMPLIANCE.md) | SOC 2 / ISO 27001 control matrix |
| [KEY-ROTATION.md](KEY-ROTATION.md) | Cryptographic key and secret management runbook (also listed under operations) |
| [AUTH_AUTHZ_REMEDIATION_PLAN.md](AUTH_AUTHZ_REMEDIATION_PLAN.md) | Auth/authorization remediation plan — cited from code and config; current-state summary in [architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md](architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md) |
| [Owner Governance — Phase 2 Security Audit](OWNER_GOVERNANCE_PHASE_3_IMPLEMENTATION_REPORT.md#merged-record-owner-governance--phase-2-security-audit) · [PHASE_3_REMEDIATION_PLAN](OWNER_GOVERNANCE_PHASE_3_IMPLEMENTATION_REPORT.md#merged-record-owner-governance--phase-3-remediation-plan) · [PHASE_3_SECURITY_VALIDATION](OWNER_GOVERNANCE_PHASE_3_IMPLEMENTATION_REPORT.md#merged-record-owner-governance--phase-3-security-validation) · [PHASE_3_IMPLEMENTATION_REPORT](OWNER_GOVERNANCE_PHASE_3_IMPLEMENTATION_REPORT.md) (also holds Phase 4) · runbooks: [operations/OWNER_GOVERNANCE.md](operations/OWNER_GOVERNANCE.md), [operations/OWNER_RECOVERY.md](operations/OWNER_RECOVERY.md) | Org Owner governance audit, plan, validation and implementation record — the three phase documents were merged into the implementation report on 2026-11-26 (all were tracked in git at `3d28c0ce`) |

## Performance

| Doc | Covers |
|---|---|
| [PERFORMANCE_REMEDIATION_STATUS.md](PERFORMANCE_REMEDIATION_STATUS.md) | **Authoritative status** of the Nov-2026 backend performance work: what is fixed, undeployed, open; activation gates; Appendix A holds the facts from the retired phase and baseline reports |
| [architecture/FRONTEND_LOADING_AND_NAVIGATION.md](architecture/FRONTEND_LOADING_AND_NAVIGATION.md) | Frontend performance (listed under architecture) |
| [Docker & Container Optimization Report](operations/DEPLOYMENT_AND_INFRASTRUCTURE.md#merged-record-docker--container-optimization-report) | Container optimisation report (2026-11-04), merged into `operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` on 2026-11-26; its per-container resource-limit findings predate the later removal of most limits |

## macOS desktop

Work in progress; not released. Start with [macos/MACOS_RELEASE_DECISION.md](macos/MACOS_RELEASE_DECISION.md).

| Doc | Covers |
|---|---|
| [MACOS_RELEASE_DECISION.md](macos/MACOS_RELEASE_DECISION.md) | Decision, readiness matrix, parity table, risk register, remaining plan; **Appendix A** architecture audit, **B** readiness audit, **C** Apple signing/notarization action plan |
| [macOS Release Security Hardening — 2026-11-03](macos/MACOS_RELEASE_DECISION.md#merged-record-macos-release-security-hardening--2026-11-03) | The fail-closed notarization change (cited from tests) |
| [macOS Apple Silicon release runbook](macos/MACOS_RELEASE_DECISION.md#merged-record-macos-apple-silicon-release-runbook) · [macOS Real-Hardware Validation Runbook](macos/MACOS_RELEASE_DECISION.md#merged-record-macos-real-hardware-validation-runbook) | Apple-silicon release procedure, with the real-hardware validation checks merged in on 2026-11-26 |
| [MACOS_LINUX_APP_PACKAGING.md](macos/MACOS_LINUX_APP_PACKAGING.md) | Unsigned test builds from Linux (how, platform constraints §9, the DMG-on-Linux experiment record §9.1; cited from build scripts) |

## Product documentation

| Doc | Covers |
|---|---|
| [USER_MANUAL.md](USER_MANUAL.md) | The user manual (source-reviewed draft): overview, getting started, navigation, modules, workflows, reports, troubleshooting, FAQs |
| [FEATURE_INVENTORY.md](FEATURE_INVENTORY.md) | Code-level feature inventory, the open product questions, and the screenshot checklist |

## Migration, deployment, integration and incident records

Added to the index on 2026-11-26 (they existed but were not listed). All are point-in-time unless they say otherwise.

| Area | Start here |
|---|---|
| Rust migration | [migration/rust/MIGRATION_STATUS.md](migration/rust/MIGRATION_STATUS.md) (current-state summary first; merged tracker, completion report, gaps, validation plan and host-gate report after it) · [OWNER_DECISIONS_REGISTER.md](migration/rust/OWNER_DECISIONS_REGISTER.md) · [Inventory completion matrix (16 entries)](migration/rust/MIGRATION_STATUS.md#merged-record-inventory-completion-matrix-16-entries) · [Cross-service contract audit (source level)](migration/rust/analysis/MASTER_MIGRATION_AUDIT.md#merged-record-cross-service-contract-audit-source-level) · one `*-migration.md` per service in [migration/rust/](migration/rust/) · audit: [analysis/MASTER_MIGRATION_AUDIT.md](migration/rust/analysis/MASTER_MIGRATION_AUDIT.md), [analysis/SERVICE_BY_SERVICE_FINDINGS.md](migration/rust/analysis/SERVICE_BY_SERVICE_FINDINGS.md) · validation evidence: [evidence/2026-11-25-remediation/FINAL_REMEDIATION_REPORT.md](migration/rust/evidence/2026-11-25-remediation/FINAL_REMEDIATION_REPORT.md), [Integration test runbook (isolated host only)](migration/rust/evidence/2026-11-25-remediation/FINAL_REMEDIATION_REPORT.md#merged-record-integration-test-runbook-isolated-host-only) |
| Rust target architecture | [architecture/rust-target/README.md](architecture/rust-target/README.md) (design record; its topic documents were merged into ten files on 2026-11-26) |
| Rust-first deploy, dual-domain release | [deployment/rust-first.md](deployment/rust-first.md), [deployment/dual-domain-operations.md](deployment/dual-domain-operations.md), [dual-domain-cicd.md](deployment/dual-domain-cicd.md), [dual-domain-rollback.md](deployment/dual-domain-rollback.md), [dual-domain-verification.md](deployment/dual-domain-verification.md), [dual-domain-deployment-audit.md](deployment/dual-domain-deployment-audit.md) |
| External mail | [external-mail/ARCHITECTURE.md](external-mail/ARCHITECTURE.md), [DEPLOYMENT.md](external-mail/DEPLOYMENT.md), [TESTING.md](external-mail/TESTING.md), [External mail — implementation report (final verification, 2026-11-24)](external-mail/ARCHITECTURE.md#merged-record-external-mail--implementation-report-final-verification-2026-11-24), [PROVIDER_REQUIREMENTS.md](external-mail/PROVIDER_REQUIREMENTS.md) |
| Donations (AEIV) | [operations/DONATIONS_AEIV_DEPLOYMENT.md](operations/DONATIONS_AEIV_DEPLOYMENT.md) (staging release report merged in) · the contract copy [`../../donations.md`](../../donations.md) |
| Analytics and meeting governance | [ANALYTICS_PROJECT_VISIBILITY_MEETING_GOVERNANCE_2026-11-25.md](ANALYTICS_PROJECT_VISIBILITY_MEETING_GOVERNANCE_2026-11-25.md) |
| Incident record | [operations/production-kafka-consumer-incident-2026-11-20.md](operations/production-kafka-consumer-incident-2026-11-20.md) |

## Per-component docs

| Doc | Covers |
|---|---|
| [Code-signing & notarization — BlissWork desktop](DESKTOP_RELEASE.md#merged-record-code-signing--notarization--blisswork-desktop) · [Microsoft Store submission — BlissWork desktop](DESKTOP_RELEASE.md#merged-record-microsoft-store-submission--blisswork-desktop) | Desktop code signing; Microsoft Store packaging and listing assets |
| [`../apps/mobile/README.md`](../apps/mobile/README.md) · [`src/calls/CALLING.md`](../apps/mobile/src/calls/CALLING.md) | Mobile app: run, push notifications, iOS build notes, meetings; in-app calling |
| [`../services/doc-converter/README.md`](../services/doc-converter/README.md) · [`../services/region-bridge/README.md`](../services/region-bridge/README.md) | Office-document sandbox; cross-region bridge |
| `Bliss-Website/` | The marketing website: **not part of this checkout** — the directory was removed in commit `ccc75ab8` (recoverable from git history); see `VM_DOCUMENTATION_REVIEW_REQUIRED.md` item A1 |

## Governance and history

[DOCUMENTATION_STANDARDS.md](DOCUMENTATION_STANDARDS.md) — one authoritative document per subject, where documents belong, when to create vs update, how to retire one, the compatibility-pointer template.
[PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md](PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md) — the single cleanup record (110 → 61 Markdown files): the dependency register for every source-cited document, the exact source edits awaiting authorization, the telemetry merge proposal, the user-manual audit, the open engineering findings (S1–S11), and the consolidation and deletion registers of all rounds. It replaces the earlier per-round reports; retire it into this index once its open items land. [Documentation finalization — compatibility pointer retirement (Phase 6)](PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md#merged-record-documentation-finalization--compatibility-pointer-retirement-phase-6) records the last step (ten reference edits, eight pointers deleted, 61 → 53); retire the two together. [Documentation closure — dependencies, findings and final consistency audit (Phase 7)](PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md#merged-record-documentation-closure--dependencies-findings-and-final-consistency-audit-phase-7) holds the current disposition of every open finding (S1–S12), the ownership-sensitive dependencies (telemetry merge, the missing owner-governance runbook, the Prometheus reload) and the observed production state; retire all three together.
[PHASE_8_PRODUCTION_ALERTING_REMEDIATION_REPORT.md](PHASE_8_PRODUCTION_ALERTING_REMEDIATION_REPORT.md) — Stage A record (2026-11-05, nothing changed in production): why no alert reaches a human (S12 root cause), all 79 alert rules classified, the corrected Redis rule, WebSocket alert coverage, exporter/tracing/retention assessments, the gated production execution and rollback plans, and the outstanding authorizations.
[PHASE_9_PRODUCTION_ALERTING_ACTIVATION_REPORT.md](PHASE_9_PRODUCTION_ALERTING_ACTIVATION_REPORT.md) — Stage A record (2026-11-05, nothing changed in production, verdict BLOCKED): updated baseline, the 58 firing alerts classified (57 false, 1 real), `ContainerMemoryNearLimit` split into three accurate alerts, all 81 rules with activation decisions, the `authorization.yml` decision, disk-capacity analysis (root disk 98.6 %), the isolated HTTPS Alertmanager test, rollback baseline, and the step-by-step Stage B runbook that waits for a real webhook URL and explicit authorization.
Removed tracked files remain in git history: `git show 8e2fe50a:Bliss-Work/<path>`.
