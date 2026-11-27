# Dual-domain rollback

**Audience:** the operator recovering from a bad or partial release.
**Purpose:** what rolls back automatically, and the exact commands for the rest.
**Last verified:** 2026-11-20. The `ROLLBACK_TAG` path of `prod-rollback` was syntax-checked only; it has not been run against production. The automatic rollback inside `prod-deploy` is pre-existing and unchanged.

## What happens automatically

| Situation | Behaviour |
|---|---|
| `prod-deploy` fails (build, health gate, smoke test) on a host | Pre-existing: that host rolls back to its `.deploy/last-good` image set and re-checks health. |
| Deploy succeeds but `release-sync`'s external verification fails (wrong version, unhealthy) | The target is rolled back to the tag it ran before the release (`prod-rollback ROLLBACK_TAG=<prev>`), `last-good` is reset to that tag, and an alert is raised. Disable with `RELEASE_AUTO_ROLLBACK=0`. |
| The gate target fails | Followers are `skipped`. Nothing after the gate is touched. Overall `failed`. |
| A follower fails | The gate stays on the new release; overall `partial`; the failed follower is reported by name. **The domains are now on different releases** until you resolve it. |
| A `manual` follower has not been deployed yet | `pending-manual`, overall `partial`. |

The previous known-good images stay available: `prod-deploy` keeps the current image plus exactly one previous image (the rollback target) per service (`KEEP_IMAGE_TAGS`, default 2 = `MAX_TOTAL_IMAGE_VERSIONS` in the `Makefile`), and `last-good` is only advanced after health and smoke checks pass.

## Manual rollback of one domain

```bash
make release-rollback TARGET=<name> ROLLBACK_TAG=<previous tag>
```

This runs `make prod-rollback PRELOADED=1 ROLLBACK_TAG=<tag>` on that target (locally, or over ssh). For a `manual` target it prints the command to run on that host. `prod-rollback` redeploys the images of `<tag>` that are still on the host, waits for health, runs the smoke test and records `<tag>` as the known-good release. It does not touch git state.

To find the previous tag: `cat .deploy/last-good` on the host *before* the failed release, or `docker images 'task-board/auth-svc'` (newest first), or `status.json` of the earlier release.

## Resolving a partial release

Choose one:

1. **Roll forward.** Fix the cause on the failed domain (see `dual-domain-verification.md` for what each check means), then repeat the manual or ssh deploy for that domain and run `make release-status RELEASE_TAG=<tag>`.
2. **Roll back the other domain** so both are on the previous release: `make release-rollback TARGET=<name> ROLLBACK_TAG=<prev>` for the gate, then `release-status RELEASE_TAG=<prev>`.

Do not retry blindly: a failed deploy may have partially applied a migration. Read the failing host's `docker compose logs` for the service that failed first. Keep schema changes additive so rolling the images back is safe.

## Databases

Rolling back images does not roll back schema or data. There is no automated database rollback and none is added here. Take a backup before a risky migration (`docs/BACKUPS.md`) and treat destructive schema changes as a separate, explicitly approved release.
