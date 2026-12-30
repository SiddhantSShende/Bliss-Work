#!/usr/bin/env python3
"""END-TO-END on SYNTHETIC data with the REAL schemas: seed disposable authdb/taskdb/messagingdb, run the production extract script
(da02_extract_readonly.sh) against them, classify the JSON, and compare with the hand-labelled expectations of tests/test_da02_synthetic.py.

  tests/e2e_pg_pipeline.py <postgres-container>      (container: superuser `taskboard`, databases authdb/taskdb/messagingdb migrated)
No production data, no network. Exit 0 = every expected label matched."""
import json, os, subprocess, sys, tempfile, uuid
HERE = os.path.dirname(os.path.abspath(__file__)); sys.path.insert(0, HERE); sys.path.insert(0, os.path.join(HERE, ".."))
from test_da02_synthetic import world, get  # noqa: E402
from da02_classify import classify  # noqa: E402

N = sys.argv[1]
NS = uuid.UUID("12345678-1234-5678-1234-567812345678")
u = lambda name: str(uuid.uuid5(NS, name))
back = {}


def U(name):
    back[u(name)] = name
    return u(name)


def sql(db, text):
    r = subprocess.run(["docker", "exec", "-i", N, "psql", "-U", "taskboard", "-d", db, "-q", "-v", "ON_ERROR_STOP=1", "-f", "-"], input=text, text=True, capture_output=True)
    if r.returncode:
        sys.exit(f"SQL failed on {db}: {r.stderr.strip()[:600]}")


w = world()
# fresh slate (idempotent)
sql("taskdb", "TRUNCATE tasks, projects, task_assignees, task_schedules CASCADE")
sql("authdb", "TRUNCATE user_roles, audit_log"); sql("messagingdb", "TRUNCATE channel_members")
org = {"A": U("orgA"), "B": U("orgB")}
ch = {c: U(c) for p in w["projects"] for c in [p["channel_id"]]}
q = []
for p in w["projects"]:
    q.append(f"INSERT INTO projects (id, org_id, name_enc, name_hash, created_by, channel_id, created_at) VALUES ('{U(p['id'])}','{org[p['org_id']]}','\\x00','\\x{uuid.uuid4().hex}','{U(p['created_by'])}','{ch[p['channel_id']]}','{p['created_at']}');")
for t in w["tasks"]:
    pr = next(x for x in w["projects"] if x["id"] == t["project_id"])
    q.append(f"INSERT INTO tasks (id, org_id, sender_id, project_id, created_at) VALUES ('{U(t['id'])}','{org[pr['org_id']]}','{U(t['sender_id'])}','{U(t['project_id'])}','{t['created_at']}');")
    for a in t["assignees"]:
        q.append(f"INSERT INTO task_assignees (task_id, org_id, assignee_id) VALUES ('{U(t['id'])}','{org[pr['org_id']]}','{U(a)}');")
for s in w["schedules"]:
    pr = next(x for x in w["projects"] if x["id"] == s["project_id"])
    arr = "ARRAY[" + ",".join(f"'{U(a)}'::uuid" for a in s["assignees"]) + "]::uuid[]" if s["assignees"] else "'{}'::uuid[]"
    q.append(f"INSERT INTO task_schedules (id, org_id, sender_id, project_id, assignee_ids, title_enc, description_enc, kind, scheduled_for, start_at, next_run_at, created_at) "
             f"VALUES ('{U(s['id'])}','{org[pr['org_id']]}','{U(s['sender_id'])}','{U(s['project_id'])}',{arr},'\\x00','\\x00','SCHEDULED','{s['created_at']}','{s['created_at']}','{s['created_at']}','{s['created_at']}');")
sql("taskdb", "\n".join(q))
# auth: current admins via user_roles; WHEN they became admin only via audit_log role changes (user_roles has no timestamp)
a = ["INSERT INTO roles (name) VALUES ('org_admin') ON CONFLICT (name) DO NOTHING;"]
for ad in w["admins"]:
    a.append(f"INSERT INTO user_roles (user_id, role_id, org_id) SELECT '{U(ad['user_id'])}', id, '{org[ad['org_id']]}' FROM roles WHERE name='org_admin';")
    if ad.get("since"):  # known promotion time -> an audit row, exactly what the application writes
        a.append(f"INSERT INTO audit_log (id, org_id, actor_id, action, target, meta, at) VALUES (gen_random_uuid(),'{org[ad['org_id']]}','{U('someone')}','member.role_changed','{U(ad['user_id'])}', "
                 f"'{{\"from\":[\"member\"],\"to\":\"org_admin\"}}'::jsonb,'{ad['since']}');")
sql("authdb", "\n".join(a))
sql("messagingdb", "\n".join(f"INSERT INTO channel_members (channel_id, org_id, user_id, joined_at) VALUES ('{ch[m['channel_id']]}','{org['A'] if 'A-' in m['channel_id'] else org['B']}','{U(m['user_id'])}','{m['joined_at']}');" for m in w["channel_members"]))

out = os.path.join(tempfile.mkdtemp(prefix="da02-"), "out.json")  # private 0700 dir: no predictable-name race (was tempfile.mktemp)
env = dict(os.environ, PG_CONTAINER=N, PGUSER_RO="taskboard")
r = subprocess.run(["bash", os.path.join(HERE, "..", "da02_extract_readonly.sh"), out], env=env, capture_output=True, text=True)
print(r.stdout.strip() or r.stderr.strip())
if r.returncode:
    sys.exit(f"extract failed: {r.stderr}")
data = json.load(open(out)); os.remove(out); os.rmdir(os.path.dirname(out))
res = classify(data)
want = classify({**w, "role_changes": [{"org_id": "A", "user_id": ad["user_id"], "at": ad["since"], "from": ["member"], "to": "org_admin"} for ad in w["admins"] if ad.get("since")], "admins": [{"org_id": ad["org_id"], "user_id": ad["user_id"]} for ad in w["admins"]]})
mism = 0
exp = {(f["project_id"], f["user_id"]): (f["class"], f["reason"]) for f in want["findings"]}
got = {(back.get(f["project_id"], f["project_id"]), back.get(f["user_id"], f["user_id"])): (f["class"], f["reason"]) for f in res["findings"]}
for k in sorted(set(exp) | set(got)):
    ok = exp.get(k) == got.get(k)
    mism += not ok
    print(("PASS " if ok else "FAIL ") + f"{k[0]:10s} {k[1]:16s} {got.get(k)}" + ("" if ok else f"   expected {exp.get(k)}"))
print("rows:", len(got), "mismatches:", mism, "| counts:", {k: v for k, v in res["counts"].items() if ":" not in k})
sys.exit(1 if mism else 0)
