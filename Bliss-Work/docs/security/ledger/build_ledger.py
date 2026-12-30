#!/usr/bin/env python3
"""Build the master ledger (CSV + summary JSON) from the AxeBOM report plus this phase's evidence.

Every status here is derived from something examined in the Phase 11 session or an earlier
documented phase. Anything not individually examined stays OPEN with an explicit basis; nothing is
promoted to FALSE_POSITIVE_VERIFIED because of its rule id alone.
"""
D = "2026-12-29"
import csv, json, re, subprocess, sys, collections

import os
HERE = os.path.dirname(os.path.abspath(__file__))
INPUTS = HERE + "/inputs"
REPO = os.environ.get("REPO", "/home/blisswork/projects/Bliss-Work")
AX = f"{REPO}/axebom-01a2bc2d-8151-7b5a-9a27-cd54bf020a49.json"
OUT = sys.argv[1]
d = json.load(open(AX))
P = json.load(open(INPUTS + "/prod_secrets.json"))
prod_fps = {x["fp"] for x in P}


def cat(p):
    pl = p.lower()
    if pl.endswith(("package-lock.json", "go.sum", "cargo.lock", "yarn.lock", ".lock")):
        return "lockfile"
    if re.search(r"(^|/)(tests?|__tests__|fixtures?|golden|testdata|mocks?|e2e|loadtest|evidence)(/|$)", pl) or re.search(
        r"(_test\.|\.test\.|\.spec\.|test_[^/]*\.py$|conftest)", pl
    ):
        return "test"
    if pl.endswith((".md", ".txt", ".pdf", ".patch", ".diff")) or "/docs/" in pl or "blisswork_remediation" in pl:
        return "docs"
    if any(s in pl for s in ("/locales/", "/i18n/", "translations")) or pl.endswith((".svg", ".map", ".min.js")):
        return "i18n/asset"
    if "/node_modules/" in pl or "/release/" in pl or "/dist/" in pl or "/vendor/" in pl:
        return "vendor/build"
    return "prod"


# ---- service line map for docker-compose.prod.yml at the scanned commit -------------------------
head = subprocess.run(["git", "-C", REPO, "show", "HEAD:Bliss-Work/docker-compose.prod.yml"], capture_output=True, text=True).stdout.split("\n")
start = next(i for i, l in enumerate(head) if l == "services:")
hdrs = [(i + 1, l[2:-1]) for i, l in enumerate(head) if i > start and re.fullmatch(r"  [A-Za-z0-9_-]+:", l)]


def service_at(line):
    cur = None
    for ln, n in hdrs:
        if ln <= line:
            cur = n
        else:
            break
    return cur


TESTED_STATEFUL = {"caddy", "redis", "postgres", "nginx", "kafka", "coturn", "livekit", "clamav"}
HARDENED = {"prometheus", "alertmanager", "grafana", "loki", "tempo", "otel-collector", "pushgateway", "kafka-exporter", "redis-exporter", "postgres-exporter"}
APPTIER = {"auth-svc", "delivery-svc", "doc-converter", "email-worker", "graph-gw", "integrations-svc", "messaging-svc", "notification-svc", "region-bridge", "sticky-relay", "sticky-svc", "task-svc", "telemetry-svc", "ws-gateway"}

rows = []


def add(**k):
    rows.append(k)


E_SEC = "SECURITY_REMEDIATION_EVIDENCE_2026-12-29.md"
# ------------------------------------------------------------------------------------------------
for x in d["code_findings"]:
    p = x["path"]; rid = x["rule_id"]; eng = x["engine"]; ln = x["start_line"]; c = cat(p)
    status, basis, ev = "OPEN", "not individually examined; bucket=%s" % c, ""
    secret_engine = eng in ("detect-secrets", "gitleaks", "trufflehog") or rid.endswith(("baee238e-1921-4801-9c3f-79ae1d7b2cbc", "487f4be7-3fd9-4506-a07a-eae252180c08"))
    if secret_engine and x["fingerprint"] in prod_fps:
        status, basis, ev = "FALSE_POSITIVE_VERIFIED", "all 172 production-path secret hits individually reviewed: placeholder / documented dev default (guarded by fail-closed prod config tests) / unit-test constant", E_SEC + "#secrets"
    elif p.endswith("docker-compose.prod.yml") and rid.endswith(("839ae57d" + "fcc0", "baa4bcb13ef8", "3c7f0320abb3", "c1b7d5544f79", "3c59e4ab5443")):
        s = service_at(ln); EV = "SECURITY_PHASE_C_INFRASTRUCTURE_2026-12-29.md"
        if rid.endswith("baa4bcb13ef8"):
            if s in ("prometheus", "alertmanager", "grafana", "loki", "tempo", "pushgateway", "kafka-exporter"):
                status, basis, ev = "FIXED_TESTED", f"service {s}: readiness healthcheck added; healthy in disposable project bwb13 (kafka-exporter also verified to go unhealthy when Kafka stops)", EV
            elif s in ("otel-collector", "redis-exporter", "postgres-exporter"):
                status, basis, ev = "BLOCKED_EXTERNAL", f"service {s}: upstream image is distroless/shell-less (no wget/curl/sh); a truthful in-container check is impossible without a custom image or sidecar (owner/upstream decision); liveness is covered by Prometheus `up`", EV
            elif s in ("web-builder", "kafka-init"):
                status, basis, ev = "FALSE_POSITIVE_VERIFIED", f"service {s} is a one-shot job that must exit (restart policy none / depends_on service_completed_successfully); a healthcheck is meaningless", EV
            else:
                status, basis, ev = "OPEN", f"service {s}: no healthcheck; cadvisor image shell availability not verified", EV
        elif rid.endswith("839ae57d" + "fcc0"):
            if s in ("caddy", "nginx"):
                status, basis, ev = "FALSE_POSITIVE_VERIFIED", f"service {s}: the host bind mounts are the read-only static web/installer directories (/home/ubuntu/BlissWork/...:ro), not sensitive host paths", EV
            else:
                status, basis, ev = "BLOCKED_EXTERNAL", "cadvisor must read / /sys /var/run and the Docker root read-only to report container metrics; removing them disables the service. Owner decision whether to run cadvisor / accept this exposure (no ACCEPTED_RISK_APPROVED exists)", EV
        elif rid.endswith(("3c7f0320abb3", "c1b7d5544f79")):
            status, basis, ev = "FALSE_POSITIVE_VERIFIED", "caddy is the only public TLS edge: ports 80 (ACME HTTP-01 + redirect) and 443 must be published on all interfaces by design; the private :8088 listener is already bound to 192.168.30.200", EV
        else:
            status, basis, ev = "BLOCKED_EXTERNAL", f"service {s}: host networking is required (LiveKit needs a contiguous 200-port UDP range; coturn relays real client IPs); owner risk acceptance needed — capabilities are dropped and no-new-privileges set", EV
    elif rid in ("kics.610e266e-6c12-4bca-9925-1ed0cd29742b", "kics.ce76b7d0-9e77-464d-b86f-c5c48e03e22d") and p.endswith("docker-compose.prod.yml"):
        s = service_at(ln)
        sec_opt = rid.startswith("kics.610e")
        if False:
            pass
        elif s in HARDENED:
            status, basis, ev = "FIXED_TESTED", f"service {s}: cap_drop ALL + no-new-privileges added to docker-compose.prod.yml; started and ran in a disposable project", "SECURITY_INFRASTRUCTURE_HARDENING_REPORT_2026-12-29.md"
        elif s in APPTIER and not sec_opt:
            status, basis, ev = "FALSE_POSITIVE_VERIFIED", f"service {s} inherits cap_drop: [ALL] + read_only via x-svc-defaults merge key; kics does not resolve YAML merges (resolved model checked with docker compose config)", "SECURITY_INFRASTRUCTURE_HARDENING_REPORT_2026-12-29.md"
        elif s in APPTIER and sec_opt:
            status, basis, ev = "FIXED_TESTED", f"service {s}: no-new-privileges now set (compose x-svc-defaults / doc-converter). The documented execve EPERM did NOT reproduce on Docker 29.1.3 / kernel 7.0: all 14 app-tier images start identically with and without it; doc-converter did a real DOCX->PDF conversion under it", "SECURITY_PHASE_C_INFRASTRUCTURE_2026-12-29.md"
        elif s in TESTED_STATEFUL:
            status, basis, ev = "FIXED_TESTED", f"service {s}: cap_drop ALL + minimal cap_add + no-new-privileges set in docker-compose.prod.yml; started, restarted and exercised on disposable volumes (see evidence). Takes effect only when the operator recreates the container", "SECURITY_PHASE_C_INFRASTRUCTURE_2026-12-29.md"
        else:
            status, basis, ev = "OPEN", f"service {s}: not hardened. cadvisor needs broad host mounts by design; web-builder/kafka-init are one-shot jobs; nats*/livekit-egress/delivery-svc are profile-only and untested (Phase C)", "SECURITY_PHASE_C_INFRASTRUCTURE_2026-12-29.md"
    elif p.endswith(("apps/web/Dockerfile", "infra/postgres/Dockerfile", "rust-services/docker/toolchain.Dockerfile")) and rid.split(".")[-1] in ("DS-0002", "CKV_DOCKER_3") or (rid == "kics.fd54f200-402c-4333-a5a4-36ef6709af2f" and p.endswith(("apps/web/Dockerfile", "infra/postgres/Dockerfile", "rust-services/docker/toolchain.Dockerfile"))):
        if p.endswith("apps/web/Dockerfile"):
            status, basis, ev = "FIXED_TESTED", "USER added; image built and run as non-root (uid 101); HTTP 200 on 8080 verified this session", "AXEBOM_PHASE_11_APPS_WEB_DOCKERFILE_VERIFICATION_2026-12-29.md"
        else:
            if "postgres" in p:
                status, basis, ev = "FIXED_TESTED", "USER postgres: image built and run in disposable volumes (fresh, restart, stock-image data copy, SIGTERM, pgbackrest); known limit: root-owned bind-mounted data dir no longer starts; image is not referenced by prod compose", "SECURITY_PHASE_B_VALIDATION_2026-12-29.md"
            else:
                status, basis, ev = "FIXED_TESTED", "USER 1000:1000: verified on a derived image of the lean toolchain (bare run uid 1000 builds in /tmp; documented cargo.sh wrapper unaffected, rc=0); full image not rebuilt (cargo install layer)", "SECURITY_PHASE_B_VALIDATION_2026-12-29.md"
    elif rid == "axebom.python.sql-string-building" or rid == "axebom.python.sql-injection-request":
        if p.endswith("telemetry-svc/app/jobs/prune.py"):
            status, basis, ev = "FIXED_TESTED", "interpolates the operator-set rollup timezone as a quoted literal (NOT a bound parameter); now validated at Settings load (IANA charset); 13 regression cases + full suite pass", E_SEC + "#sql"
        elif re.search(r"auth-svc/app/admin/(alerts|authdata)\.py|billing-svc/app/routes/packages\.py", p):
            status, basis, ev = "FALSE_POSITIVE_VERIFIED", "dynamic fragment is a code literal or fixed-key set; every value is a bound parameter (source read in full)", E_SEC + "#sql"
        elif p.endswith("telemetry-svc/app/jobs/rollup.py"):
            status, basis, ev = "FIXED_TESTED", "interpolated tz now validated at Settings load (IANA charset); 13 regression cases + full suite pass", E_SEC + "#sql"
    elif rid == "bandit.B608" and c == "prod" and p.endswith(".py") and "tools/donation-archive" not in p:
        status, basis, ev = "FALSE_POSITIVE_VERIFIED", "AST-extracted every interpolated fragment (47 distinct); each is a code literal, fixed-key clause list, constant, or index-generated placeholder; values always bound; definitions of the request-adjacent ones read", E_SEC + "#sql"
    elif rid == "bandit.B108" and c == "prod":
        status, basis, ev = "FALSE_POSITIVE_VERIFIED", "container-private /tmp (read-only rootfs + tmpfs) or chaos/test scripts; no shared-host predictable path", E_SEC + "#sast-small"
    elif rid == "bandit.B310" and c == "prod":
        status, basis, ev = "FALSE_POSITIVE_VERIFIED", "URL is operator-configured internal Pushgateway / constant 127.0.0.1 load-tool endpoint, never request-derived", E_SEC + "#sast-small"
    elif rid in ("gosec.G404",) and re.search(r"extmail/syncer|store/retry\.go|shared/backoff|ws-gateway/internal/server/replay\.go|recurrence_test", p):
        status, basis, ev = "FALSE_POSITIVE_VERIFIED", "non-security randomness (retry jitter / worker id / test seed)", E_SEC + "#sast-small"
    elif rid == "gosec.G115" and p.endswith("extmail/scan/clamav.go"):
        status, basis, ev = "FALSE_POSITIVE_VERIFIED", "end-off bounded by 64 KiB chunk constant; cannot overflow uint32", E_SEC + "#sast-small"
    elif rid == "bandit.B701" and "email-worker/app/templates" in p:
        status, basis, ev = "FALSE_POSITIVE_VERIFIED", "plain-text email environment, never rendered as markup (HTML env keeps autoescape)", E_SEC + "#sast-small"
    elif rid == "axebom.go.tls-insecure-skip-verify" and p.endswith("ws-gateway/internal/store/store.go"):
        status, basis, ev = "FIXED_TESTED", "guard refuses REDIS_TLS_SKIP_VERIFY=1 when TB_ENV is prod/production; go test ./internal/store: 8 subtests + 3 parent tests PASS (9 skip: need live Redis); resolved prod compose model shows ws-gateway TB_ENV=production via x-svc-defaults env_file, so the guard is live (earlier claim that it was inert was WRONG)", "SECURITY_POST_REVIEW_CORRECTION_REVIEW_2026-12-29.md"
    add(kind="SAST", id=x["fingerprint"], engine=eng, rule=rid, severity=x["severity"], path=p, line=ln, category=c, cwe=";".join(x.get("cwe_ids") or []), status=status, basis=basis, evidence=ev)

# ------------------------------------------------------------------------------------------------
S = {  # component prefix -> (status, basis)
    "pyjwt": ("FIXED_TESTED", "bumped to 2.15.0 (clears the 2.14.0 advisories too); resolved in all 6 services; every service suite run"),
    "pillow": ("FIXED_TESTED", "bumped to 13.0.0 (the stated fix); captcha + invite tests pass; sole remaining advisory has no fix and is not reachable (ImageMath unused)"),
    "python-multipart": ("FIXED_TESTED", "bumped to 0.0.37 (>= every stated floor); invite-batch upload tests pass"),
    "github.com/go-chi/chi": ("FIXED_TESTED", "v5.5.0; build/vet/test green in messaging-svc and notification-svc"),
    "github.com/klauspost/compress": ("FIXED_TESTED", "v1.20.2 in 6 modules; build/vet/test green"),
    "go.opentelemetry.io/otel": ("FIXED_TESTED", "v1.47.0; build/vet/test green"),
    "google.golang.org/grpc": ("FIXED_TESTED", "v1.83.2; build/vet/test green"),
    "golang.org/x/net": ("FIXED_TESTED", "v0.64.0 in every module that carries it; build/vet/test green"),
    "golang.org/x/sys": ("FIXED_TESTED", "v0.50.0 in the modules that carry the vulnerable range incl. shared/workermetrics (shared/authzver is still v0.45.0: re-check in Phase D); green"),
    "golang.org/x/crypto": ("FIXED_TESTED", "v0.59.0/v0.60.0 depending on module (Phase 10), re-verified green"),
    "golang.org/x/text": ("FIXED_TESTED", "v0.44.0 everywhere incl. kafkaauth + sticky-relay; green"),
    "github.com/emersion/go-smtp": ("FIXED_TESTED", "v0.25.1; messaging-svc build/vet/test green"),
    "vite": ("FIXED_TESTED", "override 6.4.6; npm ci + production build + typecheck pass"),
    "parse5": ("FIXED_TESTED", "override 8.1.1; npm ci + build pass"),
    "semver": ("FIXED_TESTED", "all copies now 5.7.3 / 6.3.2 / 7.8.6; npm ls reports no invalid edges; build pass"),
    "css-what": ("BLOCKED_EXTERNAL", "Phase D/B5: upstream react-native-svg (incl. latest 15.16.2) still depends on css-select ^5; the only fix path is css-select 7 (css-what 8 / domutils 4). An npm override to css-select 7.0.0 resolves cleanly (npm ls: 0 problems, mobile typecheck ok) but css-select 7 is ESM-only and a real import of react-native-svg/css FAILS under the mobile Jest (CJS) setup, while the base lock passes the same test; Metro behaviour is unverified. No code in apps/packages/services imports react-native-svg/css or css-select, so the package is not loaded or bundled by the app today. Not forced (incompatible major)", "SECURITY_PHASE_D_DEPENDENCIES_2026-12-29.md"),
    "domutils": ("BLOCKED_EXTERNAL", "Phase D/B5: same chain as css-what (react-native-svg -> css-select ^5 -> domutils ^3); fix needs css-select 7 / domutils 4, ESM-only, breaks Jest import; package not imported or bundled by the app", "SECURITY_PHASE_D_DEPENDENCIES_2026-12-29.md"),
    "exceljs": ("NOT_REPRODUCIBLE", "independent OSV scan of the lockfile reports no advisory for exceljs 4.4.0; AxeBOM states no fix exists; write-only usage"),
    "rsa": ("FALSE_POSITIVE_VERIFIED", "cargo tree -i rsa: nothing to print; lockfile-only entry from sqlx driver list, never compiled"),
    "pytest": ("FIXED_TESTED", "Phase D/B7: pytest 9.0.3 + pytest-asyncio 1.5.0 in all 19 requirements-dev.txt; auth 2188 pass (+1 pre-existing fail), billing 176, sticky 120(+7 new), integrations 229, telemetry 283, email-worker 295, task-svc 713 (+1 env error), shared packages re-run; 3 shared packages whose async tests were silently skipped now run and pass", "SECURITY_PHASE_D_DEPENDENCIES_2026-12-29.md"),
    "actions/download-artifact": ("FALSE_POSITIVE_VERIFIED", "release.yml:467 pins d3f86a10 = tag v4.3.0; advisory range is >=4.0.0,<4.1.3 (GitHub advisory API)"),
    "y18n": ("FALSE_POSITIVE_VERIFIED", "range-only match; lock resolves y18n 4.0.3/5.0.8 (patched); independent OSV scan reports none"),
    "ansi-regex": ("FALSE_POSITIVE_VERIFIED", "range-only match; lock resolves 4.1.1/5.0.1 (patched for CVE-2021-3807); OSV reports none"),
    "plist": ("FALSE_POSITIVE_VERIFIED", "range-only match; lock resolves plist 3.1.0 (patched); OSV reports none"),
    "ejs": ("FALSE_POSITIVE_VERIFIED", "3.1.10 is the current release; advisory is disputed and OSV reports none; dev tooling only"),
    "postcss": ("FALSE_POSITIVE_VERIFIED", "range-only match; lock resolves 8.5.32; OSV reports none"),
    "ws": ("FALSE_POSITIVE_VERIFIED", "range-only match; lock resolves 7.5.14 (patched); OSV reports none"),
    "minimatch": ("FALSE_POSITIVE_VERIFIED", "range-only match; root override pins ^11.0.8; OSV reports none"),
}
for x in d["sca"]["findings"]:
    comp = x["component"].split(":")[0]
    st = next((v for k, v in S.items() if comp == k or comp.startswith(k)), None)
    if comp == "pillow" and x["id"] == "CVE-2026-137940":
        st = ("BLOCKED_EXTERNAL", "no fixed version published; ImageMath (the OSV-listed vulnerable API) is not imported anywhere in this repo")
    if st is None:
        st = ("OPEN", "no disposition recorded")
    add(kind="SCA", id=x["id"], engine="AxeBOM-SCA", rule=x["id"], severity=x["severity"], path=(x["locations"] or [""])[0], line="", category=comp, cwe="", status=st[0], basis=st[1], evidence=(st[2] if len(st) > 2 else "SECURITY_DEPENDENCY_RECONCILIATION_2026-12-29.md"))

# findings that only the independent OSV scan surfaced (not in the AxeBOM report)
OSV_NEW = json.load(open(INPUTS + "/osv_new.json")) if len(sys.argv) > 2 else []
for o in OSV_NEW:
    add(kind="SCA-OSV", id=o["id"], engine="osv-scanner", rule=o["id"], severity=o["sev"], path=o["pkg"], line="", category=o["pkg"], cwe="", status=o["status"], basis=o["basis"], evidence="SECURITY_DEPENDENCY_RECONCILIATION_2026-12-29.md")

# ---- per-finding dispositions recorded by Phase E triage (ledger/dispositions/*.jsonl) ----------
# Each line: {"id","path","line","rule","status","basis","evidence"}; matched on (id, path, line, rule).
# A record may only move a row away from OPEN with a basis AND an evidence reference; anything else is rejected loudly.
ALLOWED = {"OPEN", "IN_PROGRESS", "FIXED_NOT_TESTED", "FIXED_TESTED", "FALSE_POSITIVE_VERIFIED", "DUPLICATE_VERIFIED", "NOT_REPRODUCIBLE", "ACCEPTED_RISK_APPROVED", "BLOCKED_EXTERNAL", "REOPENED"}
import glob
_idx = {(r["id"], r["path"], str(r["line"]), r["rule"]): r for r in rows}
_applied = _rejected = 0
for fn in sorted(glob.glob(HERE + "/dispositions/*.jsonl")):
    for ln, line in enumerate(open(fn), 1):
        line = line.strip()
        if not line:
            continue
        d = json.loads(line)
        key = (d["id"], d["path"], str(d["line"]), d["rule"])
        r = _idx.get(key)
        if r is None or d["status"] not in ALLOWED or (d["status"] != "OPEN" and not (d.get("basis") and d.get("evidence"))):
            _rejected += 1
            print(f"REJECTED {fn}:{ln} key={key[0][:12]}.. {d.get('status')}", file=sys.stderr)
            continue
        if d["status"] in ("FIXED_TESTED",) and not str(d["evidence"]).strip():
            _rejected += 1; continue
        r["status"], r["basis"], r["evidence"] = d["status"], d["basis"], d["evidence"]
        _applied += 1
print(f"dispositions applied={_applied} rejected={_rejected}", file=sys.stderr)

NEW = [
 ("NEW-01","apps/web non-root image failed to start (nginx cache dirs)","Bliss-Work/apps/web/Dockerfile","FIXED_TESTED","built and run as uid 101, HTTP 200 on :8080",f"AXEBOM_PHASE_11_APPS_WEB_DOCKERFILE_VERIFICATION_{D}.md","high"),
 ("NEW-02","telemetry-svc rollup_timezone interpolated into SQL unvalidated","Bliss-Work/services/telemetry-svc/app/config.py","FIXED_TESTED","validator; 13 tests pass (0 skipped) and all 8 injection cases fail on HEAD without it",f"SECURITY_POST_REVIEW_CORRECTION_REVIEW_{D}.md","medium"),
 ("NEW-03","Grafana anonymous role Admin in dev compose","Bliss-Work/docker-compose.yml","FIXED_NOT_TESTED","value changed to Viewer; dev stack not started",f"SECURITY_INFRASTRUCTURE_HARDENING_REPORT_{D}.md","medium"),
 ("NEW-04","Prior-phase doc claimed actions/download-artifact unused","Bliss-Work/.github/workflows/release.yml","FALSE_POSITIVE_VERIFIED","pinned SHA = v4.3.0; advisory range <4.1.3",f"SECURITY_DEPENDENCY_RECONCILIATION_{D}.md","low"),
 ("NEW-05","auth-svc test_recovery_after_the_deletion_has_run_cannot_resurrect_the_organisation fails (pre-existing, identical on clean HEAD and with pytest 9)","Bliss-Work/services/auth-svc/tests/integration/test_subscription_lifecycle.py","BLOCKED_EXTERNAL","the test expects a subscription_payments row for a renewal paid AFTER the organisation was deleted; events.py records such an event as orphaned (billing_events + platform alert) and org purge deletes subscription_payments. Whether a late payment must be ledgered (finance refund trail) or must not recreate data of a purged organisation is a product/billing decision that is not mine to make; neither the code nor the test was changed",f"SECURITY_PHASE_G_HISTORY_AND_TESTS_{D}.md","medium"),
 ("NEW-06","Rust migration_checksums tests fail: stale py_migration_checksums.json (pre-existing)","Bliss-Work/rust-services/crates/bliss-db/tests/data/py_migration_checksums.json","BLOCKED_EXTERNAL","regenerating the fixture would (a) drop billing-svc/0014 (deferred decision), (b) add 16 newer migrations and (c) silently CHANGE the recorded checksums of messaging-svc 0046_ext_mail.sql and 0047_ext_mail_hardening.sql, which are unmodified in git; whether those two match the ledger of the production messagingdb can only be checked by an operator (SELECT filename, checksum FROM schema_migrations). Fixture left untouched on purpose",f"SECURITY_PHASE_G_HISTORY_AND_TESTS_{D}.md","high"),
 ("NEW-07","pytest 8.3.4 dev-only advisory; needs pytest-asyncio 1.x","Bliss-Work/services/*/requirements-dev.txt","FIXED_TESTED","pytest 9.0.3 + pytest-asyncio 1.5.0 everywhere; suites re-run",f"SECURITY_PHASE_D_DEPENDENCIES_{D}.md","low"),
 ("NEW-10","shared packages kafka_lazy_producer/outbox_dlq/prune_events async tests were silently SKIPPED (unmarked async tests under pytest 8); prune_events tests were stale","Bliss-Work/services/shared/*/pyproject.toml","FIXED_TESTED","asyncio_mode=auto added; 15+19+6 tests now run and pass; stale fake corrected",f"SECURITY_PHASE_D_DEPENDENCIES_{D}.md","medium"),
 ("NEW-11","shared packages kafka_security/org_purge_tables/resilience: pytest collection error in the isolated harness (before and after)","Bliss-Work/services/shared/","OPEN","tests import sibling shared packages not on the harness path; not yet run green",f"SECURITY_PHASE_D_DEPENDENCIES_{D}.md","low"),
 ("NEW-12","sticky-svc lacked a production fail-closed config test","Bliss-Work/services/sticky-svc/tests/test_config_failclosed.py","FIXED_TESTED","7 tests added and passing",f"SECURITY_PHASE_D_DEPENDENCIES_{D}.md","low"),
 ("NEW-13","deployed nginx/Caddy port switch 80->8080 would 502 between nginx and caddy recreation; Makefile verify used port 80","Bliss-Work/Makefile","FIXED_TESTED","Makefile verify now probes :8080 (real snippet tested, old form fails); ordering hazard documented, production transition needs the owner window",f"SECURITY_PHASE_B_VALIDATION_{D}.md","high"),
 ("NEW-08","app workspace noOfficeReaders test: the guard script found a REAL violation in the tracked exceljs probe on the real tree","Bliss-Work/apps/app/src/lib/noOfficeReaders.test.ts","FIXED_NOT_TESTED","probe made write-only; node scripts/check-no-office-readers.mjs passes on the real tree; the vitest wrapper was not run in the full tree",f"SECURITY_PHASE_G_HISTORY_AND_TESTS_{D}.md","medium"),
 ("NEW-09","telemetry-svc: 2 tests permanently skipped because app.otlp_logs / app.sessionizer modules do not exist (pre-existing silent test hole)","Bliss-Work/services/telemetry-svc/tests","OPEN","found by Phase A review",f"SECURITY_POST_REVIEW_CORRECTION_REVIEW_{D}.md","low"),
 ("NEW-14","messaging-svc migrations 0046_ext_mail.sql / 0047_ext_mail_hardening.sql: on-disk checksum differs from the reference fixture although unmodified in git","Bliss-Work/services/messaging-svc/migrations","BLOCKED_EXTERNAL","operator must compare schema_migrations.checksum in the production messagingdb with the Go migrator's value for these two files before any messaging-svc deploy (Go refuses to start on a changed applied migration); production DB not readable here",f"SECURITY_PHASE_G_HISTORY_AND_TESTS_{D}.md","high"),
 ("F-1","auth-svc invites_batch parse_multipart panics on an empty multipart part (OrgAdmin-only DoS of one request)","Bliss-Work/rust-services/auth-svc/src/routes/invites_batch.rs","FIXED_TESTED","returns None instead of slicing past the end; 2 new tests pass (cargo test -p auth-svc --lib: 177 passed)",f"SECURITY_PHASE_F2_FIXES_{D}.md","low"),
 ("F-2","billing-svc parse_datetime_string byte-slices a str and can panic on non-ASCII","Bliss-Work/rust-services/billing-svc/src/dto.rs","FIXED_TESTED","str::get used; new test passes (cargo test -p billing-svc --lib: 51 passed)",f"SECURITY_PHASE_F2_FIXES_{D}.md","low"),
 ("F-4","Rust ws-gateway accepts the JWT from ?token= (SEC-01); refuses to start in production","Bliss-Work/rust-services/ws-gateway/src/bin/ws-gateway.rs","OPEN","known SEC-01: WS ticket implementation exists only for the Go gateway; Rust gateway is not deployed",f"SECURITY_PHASE_F_LANGUAGE_COVERAGE_{D}.md","low"),
 ("F-5","bliss-redis open_with_tls honoured insecure=true without a production guard","Bliss-Work/rust-services/crates/bliss-redis/src/lib.rs","FIXED_TESTED","refuses insecure TLS / #insecure URL when TB_ENV is production|prod; 4 new tests pass; ws-gateway tests 204 pass",f"SECURITY_PHASE_F2_FIXES_{D}.md","low"),
 ("F-9","tools/ws-loadgen crate lacks [lints] workspace = true (unsafe_code forbid not applied)","Bliss-Work/rust-services/tools/ws-loadgen/Cargo.toml","OPEN","info; one-line fix not applied",f"SECURITY_PHASE_F_LANGUAGE_COVERAGE_{D}.md","low"),
 ("F-11","exported MainActivity acted on EXTRA_CALL_ID from any app (show-over-lock-screen, screen-on)","Bliss-Work/apps/mobile/android/app/src/main/java/com/mayank2109/blissworkmobile/IncomingCallModule.kt","FIXED_NOT_TESTED","HMAC IntentTrust token signed into the app's own PendingIntents and verified before acting; Kotlin cannot be compiled here; source-assertion jest test androidNativeHardening passes; needs a device test of incoming call + notification tap incl. after process death",f"SECURITY_PHASE_F2_FIXES_{D}.md","medium"),
 ("F-12","attachment downloader accepted http and had no size ceiling","Bliss-Work/apps/mobile/android/app/src/main/java/com/mayank2109/blissworkmobile/AttachmentDownloadModule.kt","FIXED_NOT_TESTED","https-only and a byte ceiling (TOO_LARGE); JS error mapping + jest tests pass; not compiled/run on a device",f"SECURITY_PHASE_F2_FIXES_{D}.md","low"),
 ("F-13","exported MainActivity emits chatNotificationTap for any caller's extras","Bliss-Work/apps/mobile/android/app/src/main/java/com/mayank2109/blissworkmobile/ChatNotificationModule.kt","FIXED_NOT_TESTED","same IntentTrust token as F-11 (purpose chat); not device-tested",f"SECURITY_PHASE_F2_FIXES_{D}.md","low"),
 ("F-14","Android release builds ship without R8 minification","Bliss-Work/apps/mobile/android/app/build.gradle","BLOCKED_EXTERNAL","needs a release build + device regression run of proguard rules; not possible on this host",f"SECURITY_PHASE_F_LANGUAGE_COVERAGE_{D}.md","low"),
 ("F-15","tracked Android debug.keystore","Bliss-Work/apps/mobile/android/app/debug.keystore","OPEN","info; confirm it is the public RN default key (keytool not available here)",f"SECURITY_PHASE_F_LANGUAGE_COVERAGE_{D}.md","low"),
 ("F-16","Expo OTA updates are not code-signed","Bliss-Work/apps/mobile/app.json","BLOCKED_EXTERNAL","needs an owner-generated signing certificate and EAS configuration",f"SECURITY_PHASE_F_LANGUAGE_COVERAGE_{D}.md","medium"),
 ("F-17","iOS NSAllowsLocalNetworking true","Bliss-Work/apps/mobile/ios/BlissWorkMobile/Info.plist","OPEN","info; remove for production builds if no local-network feature needs it",f"SECURITY_PHASE_F_LANGUAGE_COVERAGE_{D}.md","low"),
 ("F-19","stale tracked apps/mobile/ios_backup project","Bliss-Work/apps/mobile/ios_backup","OPEN","info; remove from repo or document as unbuilt",f"SECURITY_PHASE_F_LANGUAGE_COVERAGE_{D}.md","low"),
]
for i,t,p,st,b,ev,sv in NEW:
    add(kind="NEW", id=i, engine="manual", rule=i, severity=sv, path=p, line="", category=t, cwe="", status=st, basis=b, evidence=ev)
# ---- rows from the final re-scan (Phase H), written by the triage as inputs/rescan_findings.json ------------------
import os
_rs = HERE + "/inputs/rescan_findings.json"
if os.path.exists(_rs):
    for x in json.load(open(_rs)):
        assert x["status"] in ALLOWED and (x["status"] == "OPEN" or (x.get("basis") and x.get("evidence"))), x
        add(kind="RESCAN", id=x["id"], engine=x["engine"], rule=x["rule"], severity=x.get("severity", "unknown"), path=x["path"], line=str(x.get("line", "")), category=x.get("category", "rescan"), cwe="", status=x["status"], basis=x["basis"], evidence=x["evidence"])
for n,r in enumerate(rows,1): r["row"]=n
rows[:] = [{"row": r["row"], **{k:v for k,v in r.items() if k!="row"}} for r in rows]
with open(OUT + ".csv", "w", newline="") as f:
    w = csv.DictWriter(f, fieldnames=list(rows[0].keys())); w.writeheader(); w.writerows(rows)

summ = {"total": len(rows)}
for k in ("kind", "status", "severity", "engine", "category"):
    summ["by_" + k] = dict(collections.Counter(r[k] for r in rows).most_common())
summ["status_by_kind"] = {kd: dict(collections.Counter(r["status"] for r in rows if r["kind"] == kd)) for kd in sorted({r["kind"] for r in rows})}
summ["sast_status_by_severity"] = {s: dict(collections.Counter(r["status"] for r in rows if r["kind"] == "SAST" and r["severity"] == s)) for s in ("high", "medium", "low", "unknown")}
json.dump(summ, open(OUT + ".summary.json", "w"), indent=1)
print(json.dumps(summ["status_by_kind"], indent=1))
