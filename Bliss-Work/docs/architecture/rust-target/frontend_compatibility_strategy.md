# Frontend Compatibility Strategy

Section 12.2 of the design brief. No frontend source is modified by this architecture or by this phase.

## 1. The shared client as the single compatibility surface (AUDIT-VERIFIED)

`packages/shared/src` is used by all three platforms:
- `ApiClient`/`CoreTransport` — REST, with a path-traversal guard (`assertSafeRequestPath`) and a bounded-JSON-response reader (`readBoundedJson`), both read in full by Phase 4.
- `ws-client/WsClient.ts` — WebSocket, with its own replay test mirroring ws-gateway's server-side replay design (client and server are symmetric by design, not accidentally compatible).
- `graphql/operations.ts` — talks to graph-gw.
- `activity/` — telemetry beacon wire format, matching telemetry-svc's `/beacon` ingest.
- `policy/` — client-side validation mirrors of server validation (e.g. `stickyPin.ts`, `mailAddress.ts`).

**What is never opened in any audit phase, and remains OPEN**: the full exported public API surface of `packages/shared` as a closed list; `packages/app` and `packages/ui`; mobile-specific networking (background execution, push registration, deep links).

## 2. API client compatibility

A Rust service's contract compliance is verified against `packages/shared`'s actual call shape, not an assumed one — before any route is ported, read the corresponding `ApiClient`/`WsClient`/GraphQL-operation call site in `packages/shared` to confirm the exact request shape expected, in addition to reading the current backend handler (`api_compatibility_architecture.md` §3's recommended closure order). This closes the gap every prior audit phase flagged as the single largest unclosed item: "the most leverage-efficient way to close this gap is not three independent per-app investigations — it is one investigation of `packages/shared/src`'s full call surface... cross-referenced against `endpoint_contracts.csv`" (AUDIT-VERIFIED recommendation, Phase 4 `frontend_backend_dependency_map.md`). **This architecture adopts that recommendation as the required method**, not as a nice-to-have: every service's migration gate (`service_migration_gate_template.md`) requires its `packages/shared` call sites identified before that service's Rust port is considered ready, even though the full call-surface enumeration itself remains an OPEN, not-yet-executed task.

## 3. WebSocket client compatibility

`WsClient.ts`'s reconnect-and-replay logic must continue to work unmodified against a Rust ws-gateway — same message envelope, same frame types, same dedup-by-`eventId` semantics (`websocket_realtime_architecture.md`). Concrete acceptance test: run `WsClient.replay.test.ts` (and any other existing frontend WS test) against a Rust ws-gateway instance before considering that port complete (`rust_acceptance_criteria.csv` row 11 extended to the client side).

## 4. Optional backend bases per platform (AUDIT-VERIFIED, Phase 1 §11, Phase 4 §6)

`ApiConfig` documents `stickyBase`, `integrationsBase`, `graphBase`, `billingBase` as explicitly **optional per platform** — each platform treats an absent base as "feature unavailable," not an error (e.g. `stickyBase` is desktop-only; mobile has no Settings surface for `integrationsBase` yet). **No frontend change is required by this migration for this mechanism** — a Rust service simply serves at the same base URL its predecessor did; the optionality logic lives entirely client-side and is untouched.

## 5. Electron dual-process architecture — existing behavior unclear pending BW2-03 resolution

The desktop app's two `ApiClient` instances (renderer + utility process, `apps/desktop/src/main/ws-process.ts`), bridged by `token-bridge.ts`'s IPC single-flight mechanism, are AUDIT-VERIFIED (Phase 3 §3, Phase 4 §9e) as correctly single-flighting same-process callers, but have no confirmed visibility into a concurrently-triggered refresh from the other process — the leading (unreproduced) explanation for BW2-03/BW3-03's intermittent-401 bug. **Classification (per brief §12.2's required categories): "existing behavior unclear"** — this architecture does not propose a backend-side change to the token/refresh contract until BW2-03 is root-caused (`open_decisions_and_blockers.md`), since changing the backend's token-refresh semantics without first confirming whether the bug is backend- or frontend-process-race-caused risks fixing the wrong layer. If reproduction confirms a frontend-only race, no backend change is needed at all; if it implicates a backend timing assumption (e.g. refresh-token one-time-rotation timing), that finding feeds directly into `authentication_and_authorization_architecture.md`'s canonical contract as a new, specific requirement.

## 6. `apps/web`, `apps/mobile`, `packages/app`, `packages/ui` — existing behavior unclear, never opened

Per brief §12.2: "cannot classify what is not yet known" is stated honestly rather than guessed at. No call-site trace exists for any of these in any of 5 audit phases. This is not treated as a migration blocker for every service (most routes these apps call are already covered by the shared-client-library argument in §1-2), but it **is** a per-service migration-gate item where a service's routes are disproportionately mobile- or web-specific (none currently identified as such — OPEN, confirm per service).

## 7. GraphQL — see `graphql_gateway_disposition.md`

No GraphQL operation has been traced to its REST-backing call through graph-gw's resolvers in any phase. This affects frontend compatibility risk assessment for any service whose data graph-gw composes over — flagged, not resolved, here.
