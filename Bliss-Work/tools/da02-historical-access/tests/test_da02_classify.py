import os, sys, unittest
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from da02_classify import classify, CONFIRMED, LEGIT, AMBIG  # noqa: E402

ORG = "org1"
def P(created="2026-01-01T00:00:00Z", creator="owner", ch="ch1"): return {"id": "p1", "org_id": ORG, "created_by": creator, "created_at": created, "channel_id": ch}
def T(i, sender, at, assignees=(), pid="p1"): return {"id": i, "project_id": pid, "sender_id": sender, "created_at": at, "assignees": list(assignees)}
def by(res):
    return {(f["user_id"]): (f["class"], f["reason"]) for f in res["findings"]}

class Classify(unittest.TestCase):
    def test_creator_and_their_assignees_are_legitimate(self):
        r = classify({"projects": [P()], "tasks": [T("t1", "owner", "2026-01-02T00:00:00Z", ["alice"])]})
        self.assertEqual(by(r)["owner"][0], LEGIT)
        self.assertEqual(by(r)["alice"], (LEGIT, "assigned_by_authorised_sender"))

    def test_member_who_files_into_someone_elses_project_is_confirmed_unauthorized(self):
        r = classify({"projects": [P()], "tasks": [T("t1", "mallory", "2026-01-02T00:00:00Z", ["mallory"])]})
        self.assertEqual(by(r)["mallory"], (CONFIRMED, "first_route_was_own_filing"))

    def test_assignees_of_an_unauthorized_filer_are_ambiguous_not_confirmed(self):
        r = classify({"projects": [P()], "tasks": [T("t1", "mallory", "2026-01-02T00:00:00Z", ["bob"])]})
        self.assertEqual(by(r)["bob"], (AMBIG, "derived_from_unauthorized"))

    def test_later_authorised_assignment_does_not_launder_an_earlier_unauthorized_entry(self):
        r = classify({"projects": [P()], "tasks": [
            T("t1", "mallory", "2026-01-02T00:00:00Z", ["mallory"]),
            T("t2", "owner", "2026-01-03T00:00:00Z", ["mallory"])]})
        self.assertEqual(by(r)["mallory"][0], CONFIRMED)  # first route stays the record

    def test_assigned_first_then_files_is_legitimate(self):
        r = classify({"projects": [P()], "tasks": [
            T("t1", "owner", "2026-01-02T00:00:00Z", ["carol"]),
            T("t2", "carol", "2026-01-03T00:00:00Z", ["carol"])]})
        self.assertEqual(by(r)["carol"][0], LEGIT)

    def test_admin_with_known_grant_time(self):
        d = {"projects": [P()], "tasks": [T("t1", "adm", "2026-01-02T00:00:00Z", ["adm"])],
             "admins": [{"org_id": ORG, "user_id": "adm", "since": "2025-12-01T00:00:00Z"}]}
        self.assertEqual(by(classify(d))["adm"], (LEGIT, "org_admin_at_filing"))

    def test_admin_granted_after_filing_is_not_retroactive(self):
        d = {"projects": [P()], "tasks": [T("t1", "adm", "2026-01-02T00:00:00Z", ["adm"])],
             "admins": [{"org_id": ORG, "user_id": "adm", "since": "2026-02-01T00:00:00Z"}]}
        self.assertEqual(by(classify(d))["adm"][0], CONFIRMED)

    def test_admin_with_unknown_grant_time_is_ambiguous(self):
        d = {"projects": [P()], "tasks": [T("t1", "adm", "2026-01-02T00:00:00Z", ["adm"])],
             "admins": [{"org_id": ORG, "user_id": "adm"}]}
        self.assertEqual(by(classify(d))["adm"], (AMBIG, "admin_time_unknown"))

    def test_admin_of_another_org_does_not_count(self):
        d = {"projects": [P()], "tasks": [T("t1", "x", "2026-01-02T00:00:00Z", ["x"])],
             "admins": [{"org_id": "other", "user_id": "x", "since": "2020-01-01T00:00:00Z"}]}
        self.assertEqual(by(classify(d))["x"][0], CONFIRMED)

    def test_channel_member_before_filing_is_ambiguous(self):
        d = {"projects": [P()], "tasks": [T("t1", "dave", "2026-01-05T00:00:00Z", ["dave"])],
             "channel_members": [{"channel_id": "ch1", "user_id": "dave", "joined_at": "2026-01-04T00:00:00Z"}]}
        self.assertEqual(by(classify(d))["dave"], (AMBIG, "channel_member_before_filing"))

    def test_channel_join_after_filing_is_the_sync_side_effect_not_an_invite(self):
        d = {"projects": [P()], "tasks": [T("t1", "dave", "2026-01-05T00:00:00Z", ["dave"])],
             "channel_members": [{"channel_id": "ch1", "user_id": "dave", "joined_at": "2026-01-05T00:00:01Z"}]}
        r = classify(d); f = [x for x in r["findings"] if x["user_id"] == "dave"][0]
        self.assertEqual((f["class"], f["in_channel_now"]), (CONFIRMED, True))

    def test_schedules_count_as_filing(self):
        d = {"projects": [P()], "schedules": [T("s1", "erin", "2026-01-05T00:00:00Z", ["erin"])]}
        self.assertEqual(by(classify(d))["erin"][0], CONFIRMED)

    def test_other_projects_are_independent(self):
        d = {"projects": [P(), {**P(), "id": "p2", "created_by": "mallory", "channel_id": "ch2"}],
             "tasks": [T("t1", "mallory", "2026-01-02T00:00:00Z", ["mallory"], "p1"),
                       T("t2", "mallory", "2026-01-02T00:00:00Z", ["mallory"], "p2")]}
        r = classify(d)
        c = {(f["project_id"], f["user_id"]): f["class"] for f in r["findings"]}
        self.assertEqual(c[("p1", "mallory")], CONFIRMED)
        self.assertEqual(c[("p2", "mallory")], LEGIT)

    def test_counts_and_no_mutation_of_input(self):
        d = {"projects": [P()], "tasks": [T("t1", "mallory", "2026-01-02T00:00:00Z", ["mallory"])]}
        import copy; before = copy.deepcopy(d)
        r = classify(d)
        self.assertEqual(d, before)
        self.assertEqual(r["counts"][CONFIRMED], 1)

if __name__ == "__main__":
    unittest.main()
