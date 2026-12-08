# DONATION — historical archive. Do not apply or run anything here.

**Audience:** engineers, operators and auditors. **Purpose:** warn anyone who opens this directory that it is a record, not a toolbox.

## Status

- **Historical archive only.** Nothing in this directory is part of BlissWork's current code, build, deployment or operations.
- **Donation functionality has been removed from BlissWork's source** (2026-12-05). The authoritative record of what was removed, what remains in the databases, and the archive and schema-removal procedure is [`../DONATIONS.md`](../DONATIONS.md). That document also states the commit and deployment status of the removal; check it, because this README does not repeat it.
- The files are retained **for historical traceability** of the three abandoned donation designs and the release-control work around them.

## Never apply or execute anything here

Patches, scripts, SQL and systemd files in this directory **must never be applied, built, installed, enabled, run or merged**. They were written for a feature that was never deployed and no longer exists; running them against the current tree or a database can fail or cause damage.

| Subdirectory | What it holds (all history) |
|---|---|
| `phase3/` | the 27-file `donation-only.patch` (+ file list, `.sha256`), a proposed compose override, a CSP patch, gap alert rules |
| `phase4/` | release-control tooling: preflight and consistency SQL, `manual-apply-0012.sh`, backup and restore-verify scripts, the donation watchdog and notifier, proposed systemd units and drop-in, the `deploy-prod` environment-gate patch |
| `phase5/` | `donation-candidate-v2.patch` and `phase5-delta.patch` (+ `.sha256`), flag-matrix tooling, and diffs of another session's edits (`other-session-evidence/`) |
| `tools/` | `sandbox-test.sh`, the sandbox test runner for those candidates (stale; its default repository path assumes the old location) |

Nine shell scripts here still carry the executable bit. That does not make them safe to run.

## Do not edit the archived files

The `.sha256` files record the hashes of the patches beside them, and several files quote their own former paths (`BLISSWORK_REMEDIATION/DONATION/…`). Leave the contents unchanged; this README is the only file added to the archive.

## Subscriptions are separate

AEIV subscription and payment integration is **a different feature and is not affected** by the donation removal or by this archive. Do not remove, revert or "clean up" subscription code, tables or migrations on the strength of anything here. Some shared pieces (for example the `billing_handover_tokens` table) serve subscriptions as well; see [`../DONATIONS.md`](../DONATIONS.md) ("What still exists, and why") and [`../AEIV_SUBSCRIPTION_INTEGRATION.md`](../AEIV_SUBSCRIPTION_INTEGRATION.md).
