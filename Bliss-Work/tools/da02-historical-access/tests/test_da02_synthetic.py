"""Accuracy validation of da02_classify.py on SYNTHETIC datasets (no production data anywhere).

1. WORLD: a hand-built multi-org history in which every expected label was decided by reading the scenario, not by running the tool.
2. PROPERTIES: seeded random histories; invariants that must hold for ANY input (order independence, no duplicates, coverage,
   monotonicity of admin evidence, creator is always legitimate, a CONFIRMED user's first route is always their own filing).
3. KNOWN-LIMITATION: documents what the tool cannot know (former admins) and that it says so.
"""
import copy, os, random, sys, unittest
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from da02_classify import classify, CONFIRMED, LEGIT, AMBIG  # noqa: E402


def ts(day, hour=0): return f"2026-02-{day:02d}T{hour:02d}:00:00Z"


def world():
    """Org A (two projects), org B (one project). Day numbers are February 2026."""
    return {
        "projects": [
            {"id": "A-roadmap", "org_id": "A", "created_by": "a-owner", "created_at": ts(1), "channel_id": "ch-A-roadmap"},
            {"id": "A-secret", "org_id": "A", "created_by": "a-owner", "created_at": ts(1), "channel_id": "ch-A-secret"},
            {"id": "B-ops", "org_id": "B", "created_by": "b-owner", "created_at": ts(1), "channel_id": "ch-B-ops"},
        ],
        "tasks": [
            # A-roadmap: the owner invites alice (assignment = legitimate invitation); alice then invites bob (she is authorised).
            {"id": "t1", "project_id": "A-roadmap", "sender_id": "a-owner", "created_at": ts(2), "assignees": ["alice"]},
            {"id": "t2", "project_id": "A-roadmap", "sender_id": "alice", "created_at": ts(3), "assignees": ["bob"]},
            # carol files into A-roadmap herself: the DA-02 hole (not creator, not admin, not assigned)
            {"id": "t3", "project_id": "A-roadmap", "sender_id": "carol", "created_at": ts(4), "assignees": ["carol", "dave"]},
            # an org admin (grant time known, BEFORE filing) files into A-secret
            {"id": "t4", "project_id": "A-secret", "sender_id": "a-admin-known", "created_at": ts(5), "assignees": []},
            # an org admin whose grant time is unknown (current admin) files into A-secret
            {"id": "t5", "project_id": "A-secret", "sender_id": "a-admin-unknown", "created_at": ts(6), "assignees": []},
            # erin was promoted to admin only AFTER she filed -> not retroactively authorised
            {"id": "t6", "project_id": "A-secret", "sender_id": "erin", "created_at": ts(7), "assignees": []},
            # frank is in the private channel (owner added him in chat) BEFORE he files: provenance unknowable -> ambiguous
            {"id": "t7", "project_id": "A-secret", "sender_id": "frank", "created_at": ts(9), "assignees": []},
            # B-ops: a user of org A (cross-org!) files into B's project; an A-admin is NOT a B admin
            {"id": "t8", "project_id": "B-ops", "sender_id": "a-admin-known", "created_at": ts(8), "assignees": []},
            # b-owner assigns gina; gina assigns herself again later (still legitimate)
            {"id": "t9", "project_id": "B-ops", "sender_id": "b-owner", "created_at": ts(2), "assignees": ["gina"]},
            {"id": "t10", "project_id": "B-ops", "sender_id": "gina", "created_at": ts(3), "assignees": ["gina"]},
        ],
        "schedules": [
            # a recurring schedule filed into B-ops by hank (not authorised) counts as a filing
            {"id": "s1", "project_id": "B-ops", "sender_id": "hank", "created_at": ts(10), "assignees": ["hank"]},
        ],
        "admins": [
            {"org_id": "A", "user_id": "a-admin-known", "since": ts(2)},
            {"org_id": "A", "user_id": "a-admin-unknown"},
            {"org_id": "A", "user_id": "erin", "since": ts(20)},
        ],
        "channel_members": [
            {"channel_id": "ch-A-secret", "user_id": "frank", "joined_at": ts(8)},
            {"channel_id": "ch-A-secret", "user_id": "ivan", "joined_at": ts(3)},  # owner-invited in chat, never touched a task
            {"channel_id": "ch-A-roadmap", "user_id": "carol", "joined_at": ts(4, 1)},  # the sync AFTER her unauthorised filing
        ],
    }


def get(res, project, user):
    for f in res["findings"]:
        if f["project_id"] == project and f["user_id"] == user:
            return f["class"], f["reason"]
    return None


class World(unittest.TestCase):
    def setUp(self):
        self.r = classify(world())

    def test_owner_created_membership(self):
        self.assertEqual(get(self.r, "A-roadmap", "a-owner"), (LEGIT, "creator"))
        self.assertEqual(get(self.r, "B-ops", "b-owner"), (LEGIT, "creator"))

    def test_legitimate_invitations_are_assignments_by_authorised_senders(self):
        self.assertEqual(get(self.r, "A-roadmap", "alice"), (LEGIT, "assigned_by_authorised_sender"))
        self.assertEqual(get(self.r, "A-roadmap", "bob"), (LEGIT, "assigned_by_authorised_sender"))  # chained invite
        self.assertEqual(get(self.r, "B-ops", "gina"), (LEGIT, "assigned_by_authorised_sender"))

    def test_admin_authorisation(self):
        self.assertEqual(get(self.r, "A-secret", "a-admin-known"), (LEGIT, "org_admin_at_filing"))
        self.assertEqual(get(self.r, "A-secret", "a-admin-unknown"), (AMBIG, "admin_time_unknown"))

    def test_promotion_after_filing_is_not_retroactive(self):
        self.assertEqual(get(self.r, "A-secret", "erin"), (CONFIRMED, "first_route_was_own_filing"))

    def test_unauthorized_task_filing_is_confirmed_and_its_assignee_is_only_ambiguous(self):
        self.assertEqual(get(self.r, "A-roadmap", "carol"), (CONFIRMED, "first_route_was_own_filing"))
        self.assertEqual(get(self.r, "A-roadmap", "dave"), (AMBIG, "derived_from_unauthorized"))

    def test_cross_org_admin_is_not_an_admin_of_the_other_org(self):
        self.assertEqual(get(self.r, "B-ops", "a-admin-known"), (CONFIRMED, "first_route_was_own_filing"))

    def test_schedules_count_as_filing(self):
        self.assertEqual(get(self.r, "B-ops", "hank"), (CONFIRMED, "first_route_was_own_filing"))

    def test_ambiguous_historical_records(self):
        self.assertEqual(get(self.r, "A-secret", "frank"), (AMBIG, "channel_member_before_filing"))
        self.assertEqual(get(self.r, "A-secret", "ivan"), (AMBIG, "channel_member_without_task_evidence"))

    def test_channel_sync_after_filing_does_not_downgrade_a_confirmed_row(self):
        f = [x for x in self.r["findings"] if x["project_id"] == "A-roadmap" and x["user_id"] == "carol"][0]
        self.assertEqual(f["class"], CONFIRMED)
        self.assertTrue(f["in_channel_now"])
        self.assertIsNotNone(f["caveat"], "a CONFIRMED row must carry the former-admin caveat when no admin history was supplied")

    def test_exact_counts(self):
        c = self.r["counts"]
        self.assertEqual(c[CONFIRMED], 4)   # carol, erin, a-admin-known@B-ops, hank
        self.assertEqual(c[AMBIG], 4)       # dave, a-admin-unknown, frank, ivan
        self.assertEqual(c[LEGIT], 7)       # A-roadmap: a-owner, alice, bob | A-secret: a-owner, a-admin-known | B-ops: b-owner, gina
        total = sum(1 for _ in self.r["findings"])
        self.assertEqual(total, c[CONFIRMED] + c[AMBIG] + c[LEGIT])


class Limitations(unittest.TestCase):
    def test_former_admin_is_reported_confirmed_but_flagged_and_history_fixes_it(self):
        d = {"projects": [{"id": "p", "org_id": "O", "created_by": "own", "created_at": ts(1), "channel_id": "c"}],
             "tasks": [{"id": "t", "project_id": "p", "sender_id": "ex-admin", "created_at": ts(5), "assignees": []}]}
        r = classify(d)  # snapshot has no ex-admin: indistinguishable from an intruder
        f = [x for x in r["findings"] if x["user_id"] == "ex-admin"][0]
        self.assertEqual(f["class"], CONFIRMED)
        self.assertIn("never an org_admin", f["caveat"])
        self.assertTrue(r["limitations"])
        d["admin_history"] = [{"org_id": "O", "user_id": "ex-admin", "from": ts(2), "to": ts(6)}]
        r2 = classify(d)
        self.assertEqual(get(r2, "p", "ex-admin"), (LEGIT, "org_admin_at_filing_per_history"))
        d["admin_history"] = [{"org_id": "O", "user_id": "ex-admin", "from": ts(2), "to": ts(5)}]  # demoted exactly at filing
        self.assertEqual(get(classify(d), "p", "ex-admin")[0], CONFIRMED)


class RoleChanges(unittest.TestCase):
    """audit_log member.role_changed rows -> admin windows -> classification."""
    def ds(self, changes, filed_day, user="u"):
        return {"projects": [{"id": "p", "org_id": "O", "created_by": "own", "created_at": ts(1), "channel_id": "c"}],
                "tasks": [{"id": "t", "project_id": "p", "sender_id": user, "created_at": ts(filed_day), "assignees": []}],
                "role_changes": [dict(org_id="O", user_id=user, at=ts(d), **{"from": f, "to": to}) for d, f, to in changes]}

    def test_promoted_before_filing_is_legitimate_even_with_no_current_admin_snapshot(self):
        self.assertEqual(get(classify(self.ds([(3, ["member"], "org_admin")], 5)), "p", "u"), (LEGIT, "org_admin_at_filing_per_history"))

    def test_promoted_after_filing_is_not_retroactive(self):
        self.assertEqual(get(classify(self.ds([(8, ["member"], "org_admin")], 5)), "p", "u")[0], CONFIRMED)

    def test_demoted_after_filing_was_an_admin_at_filing(self):
        self.assertEqual(get(classify(self.ds([(3, ["member"], "org_admin"), (9, ["org_admin"], "member")], 5)), "p", "u")[0], LEGIT)

    def test_demoted_before_filing_was_not(self):
        self.assertEqual(get(classify(self.ds([(3, ["member"], "org_admin"), (4, ["org_admin"], "member")], 5)), "p", "u")[0], CONFIRMED)

    def test_founder_whose_only_logged_event_is_a_later_demotion_was_admin_before_it(self):
        self.assertEqual(get(classify(self.ds([(9, ["org_admin"], "member")], 5)), "p", "u")[0], LEGIT)

    def test_repromotion_creates_a_second_window(self):
        ch = [(2, ["member"], "org_admin"), (3, ["org_admin"], "member"), (6, ["member"], "org_admin")]
        self.assertEqual(get(classify(self.ds(ch, 4)), "p", "u")[0], CONFIRMED)   # between the windows
        self.assertEqual(get(classify(self.ds(ch, 7)), "p", "u")[0], LEGIT)       # inside the second window

    def test_current_admin_promoted_after_filing_is_confirmed_not_ambiguous_when_history_exists(self):
        d = self.ds([(8, ["member"], "org_admin")], 5)
        d["admins"] = [{"org_id": "O", "user_id": "u"}]          # snapshot: admin NOW, grant time unknown
        self.assertEqual(get(classify(d), "p", "u")[0], CONFIRMED)
        d.pop("role_changes")                                     # without history the tool cannot know -> ambiguous
        self.assertEqual(get(classify(d), "p", "u"), (AMBIG, "admin_time_unknown"))

    def test_caveat_text_reflects_whether_role_history_was_supplied(self):
        d = self.ds([(8, ["member"], "org_admin")], 5)                      # promoted AFTER filing -> CONFIRMED
        f = [x for x in classify(d)["findings"] if x["user_id"] == "u"][0]
        self.assertIn("retention", f["caveat"])
        d.pop("role_changes"); f2 = [x for x in classify(d)["findings"] if x["user_id"] == "u"][0]
        self.assertIn("snapshot", f2["caveat"])


def random_dataset(rng: random.Random):
    users = [f"u{i}" for i in range(rng.randint(3, 9))]
    orgs = ["O1", "O2"]
    projects, tasks, schedules, admins, members, hist = [], [], [], [], [], []
    for pi in range(rng.randint(1, 4)):
        org = rng.choice(orgs)
        projects.append({"id": f"p{pi}", "org_id": org, "created_by": rng.choice(users), "created_at": ts(1), "channel_id": f"c{pi}"})
        for ti in range(rng.randint(0, 8)):
            row = {"id": f"p{pi}-t{ti}", "project_id": f"p{pi}", "sender_id": rng.choice(users), "created_at": ts(rng.randint(2, 20), rng.randint(0, 23)),
                   "assignees": rng.sample(users, rng.randint(0, 2))}
            (tasks if rng.random() < 0.8 else schedules).append(row)
        for u in rng.sample(users, rng.randint(0, 3)):
            members.append({"channel_id": f"c{pi}", "user_id": u, "joined_at": ts(rng.randint(1, 25), rng.randint(0, 23))})
    for o in orgs:
        for u in rng.sample(users, rng.randint(0, 2)):
            admins.append({"org_id": o, "user_id": u, **({"since": ts(rng.randint(1, 25))} if rng.random() < 0.6 else {})})
    return {"projects": projects, "tasks": tasks, "schedules": schedules, "admins": admins, "channel_members": members, "admin_history": hist}


class Properties(unittest.TestCase):
    SEEDS = range(300)

    def test_invariants_over_random_histories(self):
        for seed in self.SEEDS:
            rng = random.Random(seed)
            d = random_dataset(rng)
            before = copy.deepcopy(d)
            r = classify(d)
            self.assertEqual(d, before, f"seed {seed}: input mutated")
            keys = [(f["project_id"], f["user_id"]) for f in r["findings"]]
            self.assertEqual(len(keys), len(set(keys)), f"seed {seed}: duplicate (project,user)")
            seen = set(keys)
            for p in d["projects"]:  # creator always legitimate
                self.assertEqual(get(r, p["id"], p["created_by"]), (LEGIT, "creator"), f"seed {seed}")
            for kind in ("tasks", "schedules"):  # coverage: everyone involved is classified
                for ev in d[kind]:
                    self.assertIn((ev["project_id"], ev["sender_id"]), seen, f"seed {seed}")
                    for a in ev["assignees"]:
                        self.assertIn((ev["project_id"], a), seen, f"seed {seed}")
            for f in r["findings"]:
                self.assertIn(f["class"], (LEGIT, CONFIRMED, AMBIG))
                if f["class"] == CONFIRMED:
                    self.assertEqual(f["reason"], "first_route_was_own_filing")
                    ev = next(e for e in d["tasks"] + d["schedules"] if e["id"] == f["event_id"])
                    self.assertEqual(ev["sender_id"], f["user_id"], f"seed {seed}: CONFIRMED row's route must be their OWN filing")

    def test_result_does_not_depend_on_input_ordering(self):
        for seed in self.SEEDS:
            rng = random.Random(10_000 + seed)
            d = random_dataset(rng)
            base = sorted((f["project_id"], f["user_id"], f["class"], f["reason"]) for f in classify(d)["findings"])
            for k in ("projects", "tasks", "schedules", "admins", "channel_members"):
                rng.shuffle(d[k])
            again = sorted((f["project_id"], f["user_id"], f["class"], f["reason"]) for f in classify(d)["findings"])
            self.assertEqual(base, again, f"seed {seed}: order-dependent result")

    def test_more_admin_evidence_never_makes_someone_less_authorised(self):
        order = {CONFIRMED: 0, AMBIG: 1, LEGIT: 2}
        for seed in self.SEEDS:
            rng = random.Random(20_000 + seed)
            d = random_dataset(rng)
            base = {(f["project_id"], f["user_id"]): order[f["class"]] for f in classify(d)["findings"]}
            e = copy.deepcopy(d)
            # add a role-history window covering the whole period for every sender in org of their project
            org_of = {p["id"]: p["org_id"] for p in e["projects"]}
            e["admin_history"] = [{"org_id": org_of[ev["project_id"]], "user_id": ev["sender_id"], "from": ts(1), "to": None}
                                  for ev in e["tasks"] + e["schedules"]]
            after = {(f["project_id"], f["user_id"]): order[f["class"]] for f in classify(e)["findings"]}
            for k, v in base.items():
                self.assertGreaterEqual(after[k], v, f"seed {seed}: {k} got WORSE with more admin evidence")


if __name__ == "__main__":
    unittest.main()
