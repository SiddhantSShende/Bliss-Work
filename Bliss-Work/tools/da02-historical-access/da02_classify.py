#!/usr/bin/env python3
"""DA-02 historical project-access classifier (READ-ONLY analysis; changes nothing anywhere).

Background. Before the DA-02 fix, any org member could name an existing project and file a task into it; creating that task
made them "authorised" by the project predicate (sender/assignee of a task in it) and synced them into the project's
private channel. This tool replays each project's history in time order and sorts every (project, user) access into:

  LEGITIMATE            creator; assigned by someone already authorised at that time; filed while an org_admin
  CONFIRMED_UNAUTHORIZED  the user's FIRST route into the project was filing a task into it themselves, they were not
                        the creator, not an org_admin at that moment, and not previously authorised — exactly the hole
  AMBIGUOUS             needs a human: see `reason`
      channel_member_without_task_evidence  in the project's private channel now, but no task/schedule of the project involves
                        them (invited in chat by the owner? or the task that carried them was deleted). channel_members has no
                        "added_by", so provenance cannot be recovered from the data
      admin_time_unknown      filed the first task, and is an org_admin NOW, but no grant time is supplied
      derived_from_unauthorized  assigned by a sender who was themselves CONFIRMED_UNAUTHORIZED at that moment
      channel_member_before_filing  already in the project channel before filing (invited through chat?), no inviter on record

LIMITATIONS (also emitted in the output as `limitations`): (a) `admins` is a snapshot of CURRENT org_admins unless `admin_history`
windows are supplied or can be derived from `role_changes` (audit_log `member.role_changed`; history, when it exists for a user, outranks the snapshot), so a FORMER org_admin who filed while an admin is reported CONFIRMED_UNAUTHORIZED — every CONFIRMED row must be
checked against that org's role history/audit log before any action; (b) a task that was deleted leaves no evidence; (c) channel
membership has no inviter. It never revokes anything. Names are encrypted at rest and are neither read nor needed: only ids and timestamps.

Input: one JSON document (see tests/ for the exact shape); output: JSON + a counts-only text summary.
Timestamps are ISO-8601 strings or datetimes.
"""
from __future__ import annotations

import json
import sys
from collections import defaultdict
from datetime import datetime, timezone

LEGIT, CONFIRMED, AMBIG = "LEGITIMATE", "CONFIRMED_UNAUTHORIZED", "AMBIGUOUS"


def _t(v):
    if isinstance(v, datetime):
        return v if v.tzinfo else v.replace(tzinfo=timezone.utc)
    return datetime.fromisoformat(str(v).replace("Z", "+00:00"))


_BEGINNING = datetime(1970, 1, 1, tzinfo=timezone.utc)


def derive_admin_history(role_changes) -> list:
    """Turn audit_log `member.role_changed` rows into org_admin windows [{org_id,user_id,from,to}] (to is None while still open)."""
    out, per = [], defaultdict(list)
    for r in role_changes or []:
        per[(r["org_id"], r["user_id"])].append((_t(r["at"]), set(r.get("from") or []), r.get("to")))
    for (org, user), evs in per.items():
        open_from = None
        for at, before, to in sorted(evs, key=lambda e: e[0]):
            if open_from is None and "org_admin" in before and to != "org_admin":
                out.append({"org_id": org, "user_id": user, "from": _BEGINNING.isoformat(), "to": at.isoformat()})
                continue
            if to == "org_admin" and open_from is None:
                open_from = at
            elif to != "org_admin" and open_from is not None:
                out.append({"org_id": org, "user_id": user, "from": open_from.isoformat(), "to": at.isoformat()})
                open_from = None
        if open_from is not None:
            out.append({"org_id": org, "user_id": user, "from": open_from.isoformat(), "to": None})
    return out


def classify(data: dict) -> dict:
    """Return {"findings": [...], "counts": {...}}. `data` keys:
    projects[{id,org_id,created_by,created_at,channel_id}], tasks[{id,project_id,sender_id,created_at,assignees:[uid]}],
    schedules[{id,project_id,sender_id,created_at,assignees:[uid]}],
    admins[{org_id,user_id,since?}] (org_admin role holders; `since` optional ISO time),
    admin_history[{org_id,user_id,from,to?}] (optional: closed/open windows when the user held org_admin; covers former admins),
    role_changes[{org_id,user_id,at,from:[role],to:role}] (optional: authdb audit_log 'member.role_changed' rows; turned into
    admin_history windows by derive_admin_history — promotion opens a window, any other target role closes it; a first event that
    is a demotion from org_admin opens a window at the beginning of time),
    channel_members[{channel_id,user_id,joined_at}]."""
    admins = defaultdict(dict)  # org -> user -> since|None
    for a in data.get("admins", []):
        admins[a["org_id"]][a["user_id"]] = _t(a["since"]) if a.get("since") else None
    history = defaultdict(list)  # (org, user) -> [(from, to|None)]
    for h in list(data.get("admin_history", [])) + derive_admin_history(data.get("role_changes")):
        history[(h["org_id"], h["user_id"])].append((_t(h["from"]), _t(h["to"]) if h.get("to") else None))

    def was_admin_at(org, user, at):
        return any(a <= at and (b is None or at < b) for a, b in history.get((org, user), []))

    joined = {}
    for m in data.get("channel_members", []):
        joined[(m["channel_id"], m["user_id"])] = _t(m["joined_at"])

    events = defaultdict(list)
    for kind, rows in (("task", data.get("tasks", [])), ("schedule", data.get("schedules", []))):
        for r in rows:
            if r.get("project_id"):
                events[r["project_id"]].append((_t(r["created_at"]), kind, r))

    findings = []
    for p in data.get("projects", []):
        pid, org, creator = p["id"], p["org_id"], p["created_by"]
        pcreated = _t(p["created_at"])
        status = {creator: (LEGIT, "creator", pcreated, None)}  # user -> (class, reason, at, event)
        for at, kind, ev in sorted(events.get(pid, []), key=lambda x: (x[0], str(x[2]["id"]))):
            s = ev["sender_id"]
            s_state = status.get(s)
            sender_ok = False
            if s_state is not None and s_state[0] == LEGIT:
                sender_ok = True
            elif s_state is None and was_admin_at(org, s, at):
                status[s] = (LEGIT, "org_admin_at_filing_per_history", at, ev["id"])
                sender_ok = True
            elif s_state is None:
                adm = admins[org].get(s, "absent")
                if (org, s) in history:
                    adm = "absent"  # role history exists for this user and says they were NOT an admin at filing: it outranks the bare snapshot
                if adm != "absent":
                    if adm is not None and adm <= at:
                        status[s] = (LEGIT, "org_admin_at_filing", at, ev["id"])
                        sender_ok = True
                    elif adm is None:
                        # admin NOW, grant time unknown: cannot say they were one at filing time
                        status[s] = (AMBIG, "admin_time_unknown", at, ev["id"])
                    # admin granted AFTER filing: falls through to unauthorized
                if s not in status:
                    cm = joined.get((p.get("channel_id"), s))
                    if cm is not None and cm < at:
                        status[s] = (AMBIG, "channel_member_before_filing", at, ev["id"])
                    else:
                        status[s] = (CONFIRMED, "first_route_was_own_filing", at, ev["id"])
            # derive assignees
            for a in ev.get("assignees", []):
                if a in status:
                    continue
                if sender_ok:
                    status[a] = (LEGIT, "assigned_by_authorised_sender", at, ev["id"])
                elif status.get(s, (None,))[0] == CONFIRMED or status.get(s, (None,))[0] == AMBIG:
                    status[a] = (AMBIG, "derived_from_unauthorized", at, ev["id"])
        ch = p.get("channel_id")
        for (c_id, u), jt in joined.items():
            if ch is not None and c_id == ch and u not in status:
                status[u] = (AMBIG, "channel_member_without_task_evidence", jt, None)
        for u, (cls, reason, at, ev_id) in status.items():
            findings.append({
                "project_id": pid, "org_id": org, "user_id": u, "class": cls, "reason": reason,
                "first_access_at": at.isoformat(), "event_id": ev_id,
                "caveat": (None if cls != CONFIRMED else
                           "role history supplied (audit_log): confirm audit_log retention reaches back past the filing date"
                           if history else
                           "current-admin snapshot only: confirm this user was never an org_admin of this org at that time"),
                "in_channel_now": (p.get("channel_id"), u) in joined,
                "channel_joined_at": joined[(p.get("channel_id"), u)].isoformat() if (p.get("channel_id"), u) in joined else None,
            })
    counts = defaultdict(int)
    for f in findings:
        counts[f["class"]] += 1
        counts[f"{f['class']}:{f['reason']}"] += 1
    return {"findings": findings, "counts": dict(sorted(counts.items())),
            "limitations": ["admins is a current snapshot unless admin_history is supplied",
                            "deleted tasks leave no evidence", "channel_members has no inviter column"]}


def summary(res: dict) -> str:
    lines = [f"{k}: {v}" for k, v in res["counts"].items()]
    projs = {f["project_id"] for f in res["findings"]}
    unauth_projs = {f["project_id"] for f in res["findings"] if f["class"] == CONFIRMED}
    lines.append(f"projects analysed: {len(projs)}; projects with >=1 confirmed unauthorized entry: {len(unauth_projs)}")
    return "\n".join(lines)


if __name__ == "__main__":
    doc = json.load(open(sys.argv[1]) if len(sys.argv) > 1 and sys.argv[1] != "-" else sys.stdin)
    out = classify(doc)
    if "--counts-only" in sys.argv:
        print(summary(out))
    else:
        print(json.dumps(out, indent=2))
        print(summary(out), file=sys.stderr)
