# Documentation standards

**Purpose.** Keep the documentation set small, accurate and findable: where a document belongs, when to write a new one, and how to retire one.
**Scope.** Every Markdown file under `Bliss-Work/docs/`, the per-component docs beside the code, and `Bliss-Website/README.md`. Machine-readable specs and config are not documentation and are never removed by a doc cleanup.
**Last verified:** 2026-11-05 (updated in the Phase 5 cleanup).

> **Do not create a new Markdown report for every completed task or investigation. Update the existing authoritative document whenever practical.**

**Core rules**

1. **One authoritative document per technical subject.** If two documents answer the same question, one of them is wrong or redundant: merge them.
2. **Findings go into the owning document, not into a report.** When an audit, investigation or remediation finishes, put its conclusions, decisions, measurements (with method) and *unresolved* findings into the document that owns the subject, then delete the working paper. A finished phase does not get its own permanent file.
3. **Every document has a stated audience and purpose** (first lines). A new document without both is not accepted.
4. **History is kept only for continuing value** — technical, operational, legal or compliance. "It took effort to write" and "it records what we did" are not reasons. Git is the archive; there is no `docs/archive/`.
5. **Do not move documents to look smaller.** A cleanup is measured by documents merged or removed, not relocated.
6. **No duplicate documents on one subject** — telemetry, architecture, deployment or anything else. A second document on an existing subject is merged into the first or not created; if another author's work is in flight, propose the merge to its owner instead of overwriting it.
7. **Source comments point at current documentation.** A comment, help text or log message that names a document names the authoritative one for that subject, not a retired report. Whoever next edits a citing line repoints it; a documentation-only change may not edit source, so it leaves a compatibility pointer (below) and records the proposed edit.
8. **Compatibility pointers contain only what their dependency needs.** A document kept alive only because source cites its path is reduced to: the fact the citation relies on, the pointer to the authoritative document, the `git show <commit>:<path>` recovery command, and the line saying when to delete it. Everything else moves to the owning document first.
9. **A new document needs a written justification** (§3) in the change that adds it: the subject, why no existing document can own it, the audience, and the retirement trigger if it is temporary.
10. **Changing an authoritative document keeps its neighbours true**: update `README.md`'s index, inbound links, *Last verified*, and any compatibility pointer that quotes it, in the same change.

## 1. Where things belong

| Kind | Location | Examples |
|---|---|---|
| How a subsystem works **now** (design, behaviour, limits, status of what is built vs proposed) | `docs/architecture/<TOPIC>.md` | `REDIS_AND_SCALABILITY`, `AUTHENTICATION_AND_SESSION_MANAGEMENT`, `FRONTEND_LOADING_AND_NAVIGATION`, `WEBSOCKET_ARCHITECTURE` |
| How to deploy, release, back up, rotate, recover | `docs/operations/<TOPIC>.md` for the map; focused runbooks stay at `docs/` if code, config or workflows cite their path | `operations/DEPLOYMENT_AND_INFRASTRUCTURE`, `DEPLOY`, `BACKUPS`, `KEY-ROTATION` |
| Security, threat model, compliance | `docs/` (`SECURITY`, `THREAT_MODEL`, `COMPLIANCE`) | |
| A platform with its own release chain | `docs/<platform>/` | `docs/macos/` |
| Documentation for one package/app/service | beside the code (`apps/<app>/`, `services/<svc>/README.md`) | `DESKTOP_RELEASE.md` (section "Merged record: Code-signing & notarization — BlissWork desktop") |
| End-user manual and feature inventory | `docs/USER_MANUAL.md`, `docs/FEATURE_INVENTORY.md` (open product questions and the screenshot checklist are sections of the latter) | |
| Decisions that explain *why* | a section in the architecture doc that the decision shapes; a standalone `*-DECISION.md` only if code or config cites it | `SEARCH-DECISION.md` |

There is no `docs/archive/`. A document is either current, or it is deleted and recoverable from git (§5). Moving stale files into an archive directory only hides them.

## 2. Naming

- `UPPER_SNAKE_CASE.md` for topic documents, as the existing set does (a few older runbooks use hyphens: do not rename them — see §6).
- Name the **subject**, not the event: `REDIS_AND_SCALABILITY.md`, never `REDIS_PHASE_3_REPORT.md`, `AUDIT_2026_11.md` or `FINAL_REVIEW_V2.md`.
- No dates, version numbers, phase numbers or commit hashes in a new file name. Put them in the document's *Last verified* line.

## 3. Create or update?

Update the authoritative document when the change is about a subject that already has one. Create a new file only if **all** of these hold:

1. No existing document owns the subject (check `docs/README.md` and `grep -ril <topic> docs`).
2. It will stay true for a long time, or it is a runbook someone will execute.
3. It has a clear audience that the existing documents do not serve.

Anything else — an investigation, a remediation phase, a test run, a review — is a section in the owning document or part of the commit message / PR description. If a long investigation produced evidence worth keeping, keep the **conclusions and the numbers with their method**, not the diary.

## 4. Standard structure

Every architecture and operations document uses these headings, in this order, omitting a heading only when it truly does not apply:

1. **Purpose** — one paragraph: what question this document answers.
2. **Scope** — what is covered and what is explicitly not, with links to the neighbouring documents.
3. **Current implementation** — what exists in the tree today. Mark each claim's evidence: *measured* (with how and when), *verified in code* (file), *documented only*, or *unverified*.
4. **Technical details** — protocols, schemas, tables, diagrams, configuration.
5. **Operational instructions** — commands to run, in the order to run them; mark commands that change state **[WRITE]**.
6. **Known limitations** — including what has *not* been tested or deployed.
7. **Related documentation** — links, including what was merged into this document and where the old text can be recovered.
8. **Last verified** — an absolute date and what it was verified against (working tree, a commit, a live system). If the document was not checked against the live system, say so.

### Status vocabulary

Use these words, and only for what they mean:

| Word | Meaning |
|---|---|
| **Implemented / verified** | in the tree, and a test or measurement the document cites exercised it |
| **Implemented / unverified** | in the tree, no test or measurement cited |
| **Deployed** | running in production — state *how and when this was checked*; otherwise write "deployment unknown" |
| **Proposed** | a design nobody has built |
| **Rejected** | considered and decided against; keep the reason |
| **Deferred** | wanted, not scheduled; keep the trigger that would revive it |

Never present a modelled or theoretical capacity as measured, and never write "fixed" for something that is only in the working tree without saying so.

## 5. Retiring a document

**Source-referenced documents.** If source, config, a workflow, an alert rule or a test cites a document by path, the path must keep resolving, because those files may not be edited by a documentation change. Do not keep the whole historical report for that reason: keep the **cited sections** (or a short pointer to the authoritative document) at that path, and move everything else. Record the reference and the reason in the cleanup record. When the citing file is next edited for another reason, repoint it and then retire the pointer.

A document is retired when its content is merged into the authoritative document, or it is wrong beyond repair, or it describes a finished one-off task whose conclusions are recorded elsewhere. Procedure:

1. Search the **whole repository** (source, config, workflows, alert rules, compose, scripts, and every Markdown file) for the file name and path. A reference from source or config means the file keeps its path; source is not edited to remove a doc reference.
2. Move anything unique into the owning document first (decisions, measurements with method, runbook steps, evidence of fixes). Do not carry over exec summaries, change lists, per-run logs or "next steps" that are already done.
3. Repoint every inbound link, then verify none remain.
4. Delete the file. Put the old path and the recovery command in the owning document's *Related documentation* (`git show <commit>:<path>`). Untracked files have no recovery path: commit or copy them first.
5. Never delete a file that another contributor or session created and has not committed. Flag it for its owner.

### Compatibility pointer template

```markdown
# <Original title>

> **Compatibility pointer (reduced <date>).** The full report was retired; this file exists only because <citing file(s)> cite it. Current state and procedures: [`<authoritative doc>`](<path>). Full text: `git show <commit>:<path>`. Delete this file when the citing comment is repointed.

**What the citing code relies on:** <the one fact, number or procedure, in a few lines>
```

## 6. Link maintenance

- Use relative links. A link to a file that is renamed or removed is a defect of the change that renamed it: fix it in the same change.
- Some documents are cited from source code, alert rules, workflows or tests (comments such as "see docs/…§H"). **Their path and section numbers are an interface.** Check with `grep -rn "<file name>" --exclude-dir=node_modules --exclude-dir=.git .` before renaming, and record the dependency in the document's banner so the next person sees it.
- Verify with a link check over all Markdown **and** a repository-wide search; the two answer different questions (broken links vs. references from non-Markdown files).

## 7. Time-sensitive statements

- Date every statement about what is deployed, undeployed, running or open, and say what it was checked against. "Not deployed" without a date rots within a week.
- Prefer a pointer to the check (`docker inspect …`, `git log -1 <path>`) over a recorded answer.
- Do not state numbers from a README or another document without checking the code, the config or a live source. When a number cannot be checked, say so in the sentence.
- Do not put secrets, tokens, real hostnames' credentials or customer data in documentation. Show variable **names**, never values.

## 8. Proposals vs implemented

A design that is not built lives in the architecture document under a heading that says **Proposed**, with the evidence for it and the decision that is pending. When it is built, the same section is rewritten as implementation and the *Proposed* text is deleted. A separate "plan" document is acceptable only while the work is in flight, and is deleted (conclusions merged) when it lands.

## 9. Temporary agent and analysis reports

Reports produced by an assistant or a one-off audit are working papers. Write them to a scratch location outside the repository, or into the owning document as a section. If a report must be committed (for example because the task required a deliverable), it needs an owner, a retirement trigger written at the top, and an entry in `docs/README.md`. **After consolidation it is removed**: unresolved findings move into the owning document first, completed ones are summarised there or dropped. Cleanup records follow the same rule — keep one (`PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md`), updated in place, not one per round.

## 10. Housekeeping checklist before merging a documentation change

- [ ] The owning document was updated rather than a new file added.
- [ ] *Last verified* is today's date and states what was checked.
- [ ] Every command in the text exists (Makefile target, script, workflow); none was invented.
- [ ] Inbound links and `docs/README.md` updated; no references to removed files remain.
- [ ] Source-cited sections were not renumbered.
- [ ] Status words follow §4; nothing theoretical is presented as measured.

## Related documentation

[`README.md`](README.md) (the index) · [`PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md`](PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md) (the cleanup record; it absorbed the earlier per-round reports).
