"""Tests for scripts/check-retired-domains.py (run: python3 -m unittest scripts/check_retired_domains_test.py).

Hostnames are assembled from fragments so this file never contains a retired name.
Each test builds a throwaway git repository and runs the real guard against it.
"""
import base64
import importlib.util
import io
import subprocess
import tempfile
import unittest
from pathlib import Path

_spec = importlib.util.spec_from_file_location("guard", Path(__file__).with_name("check-retired-domains.py"))
guard = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(guard)

Z = "rnr" + "techs"
OLD_A = "bliss" + "work." + Z + ".com"
OLD_B = "communi" + "cation." + Z + ".com"
ALLOW = guard.ALLOWLIST_REL


def make_repo(files: dict[str, str]) -> Path:
    d = Path(tempfile.mkdtemp())
    subprocess.run(["git", "init", "-q", str(d)], check=True)
    for rel, body in files.items():
        p = d / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(body, encoding="utf-8")
    return d


def run(files, strict=False):
    d = make_repo(files)
    buf = io.StringIO()
    rc = guard.run(d, strict, out=buf)
    return rc, buf.getvalue()


class Detection(unittest.TestCase):
    def assertFlags(self, body, cat=None):
        rc, out = run({"Bliss-Work/x.conf": body})
        self.assertEqual(rc, 1, out)
        if cat:
            self.assertIn(cat, out)

    def test_clean_repo_passes(self):
        rc, out = run({"a.txt": "https://app.blissworknetwork.com/api\n"})
        self.assertEqual(rc, 0, out)

    def test_plain_hosts(self):
        self.assertFlags(f"url=https://{OLD_A}/x", "retired-host")
        self.assertFlags(f"url=https://{OLD_B}/x", "retired-host")

    def test_case_insensitive(self):
        self.assertFlags(f"HTTPS://{OLD_B.upper()}/")

    def test_url_encoded_and_bracketed(self):
        self.assertFlags(OLD_B.replace(".", "%2e"))
        self.assertFlags(OLD_B.replace(".", "%2E"))
        self.assertFlags(OLD_A.replace(".", "[.]"))
        self.assertFlags(OLD_A.replace(".", "\\."))
        self.assertFlags(OLD_A.replace(".", "\\x2e"))
        self.assertFlags(OLD_A.replace(".", "\\u002e"))
        self.assertFlags(OLD_A.replace(".", "&#46;"))

    def test_split_string_literal(self):
        self.assertFlags('host = "communi" + "cation" + ".' + Z + '" + ".com"', "split-literal-host")

    def test_base64_all_alignments(self):
        for host in (OLD_A, OLD_B):
            for pad in (b"", b"x", b"xy"):
                enc = base64.b64encode(pad + host.encode()).decode()
                self.assertFlags(f"blob: {enc}", "base64")

    def test_hex(self):
        self.assertFlags("h=" + OLD_B.encode().hex(), "hex-encoded-host")

    def test_other_subdomain_of_zone(self):
        self.assertFlags(f"https://mail.{Z}.com/", "retired-zone-subdomain")

    def test_vps_ip(self):
        self.assertFlags("ip 51.68." + "220.117", "retired-vps-ip")

    def test_apex_and_email_are_not_flagged(self):
        # The canonical host CNAMEs to the apex today, so the apex is a live dependency.
        rc, out = run({"a.md": f"app CNAME -> {Z}.com\nacme: you@{Z}.com\nwww.{Z}.com\n"})
        self.assertEqual(rc, 0, out)

    def test_canonical_lookalike_not_flagged(self):
        rc, out = run({"a.md": "app.blissworknetwork.com.evil.example, blissworknetwork.com\n"})
        self.assertEqual(rc, 0, out)

    def test_name_in_path(self):
        rc, out = run({f"deploy/{OLD_A}.conf": "ok\n"})
        self.assertEqual(rc, 1, out)
        self.assertIn("in path", out)

    def test_binary_files_skipped(self):
        d = make_repo({})
        (d / "b.bin").write_bytes(b"\0\0" + OLD_A.encode())
        buf = io.StringIO()
        self.assertEqual(guard.run(d, False, out=buf), 0, buf.getvalue())

    def test_untracked_files_are_scanned(self):
        # git ls-files --others: a new, not-yet-added file must not slip past CI-on-checkout parity.
        rc, out = run({"new.yml": f"BASE=https://{OLD_B}"})
        self.assertEqual(rc, 1, out)


class Allowlist(unittest.TestCase):
    def test_listed_file_is_exempt(self):
        rc, out = run({"docs/h.md": OLD_B, ALLOW: "docs/h.md | dated incident record\n"})
        self.assertEqual(rc, 0, out)

    def test_other_files_still_flagged(self):
        rc, out = run({"docs/h.md": OLD_B, "src/a.ts": f'"https://{OLD_A}"', ALLOW: "docs/h.md | record\n"})
        self.assertEqual(rc, 1, out)
        self.assertIn("src/a.ts", out)
        self.assertNotIn("docs/h.md:", out)

    def test_reason_is_mandatory(self):
        rc, out = run({"docs/h.md": OLD_B, ALLOW: "docs/h.md\n"})
        self.assertEqual(rc, 1, out)
        self.assertIn("reason is mandatory", out)
        rc, out = run({"docs/h.md": OLD_B, ALLOW: "docs/h.md |   \n"})
        self.assertEqual(rc, 1, out)

    def test_stale_entry_warns_and_fails_when_strict(self):
        files = {"docs/h.md": "clean now\n", ALLOW: "docs/h.md | record\n"}
        rc, out = run(files)
        self.assertEqual(rc, 0, out)
        self.assertIn("stale", out)
        rc, out = run(files, strict=True)
        self.assertEqual(rc, 1, out)

    def test_guard_and_allowlist_do_not_exempt_themselves_from_nothing(self):
        # Self files are skipped; a copy elsewhere is not.
        rc, out = run({"copy/check.py": OLD_B})
        self.assertEqual(rc, 1, out)


class RepoState(unittest.TestCase):
    def test_this_repository_is_clean(self):
        root = Path(__file__).resolve().parents[2]
        buf = io.StringIO()
        self.assertEqual(guard.run(root, strict_allowlist=True, out=buf), 0, buf.getvalue())


class WorkflowSafety(unittest.TestCase):
    """The deploy workflows must not be able to target the retired VPS or be silently re-enabled.
    Text-based on purpose (no PyYAML dependency in CI)."""

    ROOT = Path(__file__).resolve().parents[2]
    WF = ROOT / ".github" / "workflows"

    def test_deploy_site_workflow_stays_disabled(self):
        t = (self.WF / "deploy-site.yml").read_text(encoding="utf-8")
        on_block = t.split("\non:\n", 1)[1].split("\n\n", 1)[0]
        for trig in ("push:", "pull_request", "schedule:", "workflow_run", "release:"):
            self.assertNotIn(trig, on_block, f"deploy-site.yml must not auto-trigger ({trig})")
        self.assertIn("workflow_dispatch", on_block)
        self.assertRegex(t, r"(?m)^    if: \$\{\{ false \}\}", "the job must stay gated off until the website's own repo owns its deploy")

    def test_every_ssh_step_has_the_retired_vps_tripwire(self):
        checked = 0
        for wf in sorted(self.WF.glob("*.yml")):
            text = wf.read_text(encoding="utf-8")
            if wf.name == "deploy-site.yml":
                continue  # disabled; covered above
            for step in re.split(r"\n\s*- (?=name:|uses:|run:)", text):
                if 'ssh-keyscan -H "$VPS_HOST"' in step:
                    checked += 1
                    self.assertIn('R4="', step, f"{wf.name}: an SSH step to $VPS_HOST lacks the retired-VPS tripwire")
                    self.assertIn("is the retired VPS", step, f"{wf.name}: tripwire message missing")
        self.assertGreaterEqual(checked, 3, "expected the deploy-prod step and both release.yml steps")

    def test_ci_runs_the_guard_before_deploy(self):
        ci = (self.WF / "ci.yml").read_text(encoding="utf-8")
        self.assertIn("retired-domains:", ci)
        self.assertIn("check-retired-domains.py --strict-allowlist", ci)
        dp = (self.WF / "deploy-prod.yml").read_text(encoding="utf-8")
        self.assertIn('workflows: ["CI"]', dp, "deploy-prod must stay gated on the CI workflow that runs the guard")


class PublicLegalPages(unittest.TestCase):
    """The pages Microsoft's reviewers (and every client's Privacy link) reach must stay verbatim copies of the
    reviewed texts, and the copy that ships in the web image must equal the staged one."""

    ROOT = Path(__file__).resolve().parents[1]

    def _load_renderer(self):
        spec = importlib.util.spec_from_file_location("render", self.ROOT / "scripts" / "legal" / "render-public-pages.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        return mod

    def test_staged_pages_are_current_and_verbatim(self):
        mod = self._load_renderer()
        for path, text in mod.build().items():  # build() aborts on any wording difference
            self.assertTrue(path.exists(), f"missing staged page {path}")
            self.assertEqual(path.read_text(encoding="utf-8"), text, f"{path} is stale: re-run scripts/legal/render-public-pages.py")

    def test_web_image_ships_identical_copies(self):
        for d in ("privacy", "terms", "dpa"):
            staged = (self.ROOT / "docs" / "legal" / "public-pages" / d / "index.html").read_bytes()
            shipped = (self.ROOT / "apps" / "web" / "public" / d / "index.html")
            self.assertTrue(shipped.exists(), f"apps/web/public/{d}/index.html missing: the web image would not serve /{d}")
            self.assertEqual(shipped.read_bytes(), staged, f"apps/web/public/{d}/index.html differs from the staged page")

    def test_client_links_point_at_pages_that_exist(self):
        text = (self.ROOT / "packages" / "shared" / "src" / "legal.ts").read_text(encoding="utf-8")
        for key, d in (("privacyPolicy", "privacy"), ("termsOfService", "terms"), ("dataProcessingAddendum", "dpa")):
            m = re.search(rf'{key}:\s*"https://([^/"]+)/([^"]+)"', text)
            self.assertIsNotNone(m, key)
            host, path = m.group(1), m.group(2)
            self.assertEqual(host, "app.blissworknetwork.com", f"{key} must use the canonical host, which serves the static page")
            self.assertEqual(path, d)
            self.assertTrue((self.ROOT / "apps" / "web" / "public" / path / "index.html").exists(), f"/{path} has no page in apps/web/public")


import re  # noqa: E402  (used by WorkflowSafety)


if __name__ == "__main__":
    unittest.main()
