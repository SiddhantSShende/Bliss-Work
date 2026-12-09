#!/usr/bin/env bash
# DA-02 historical-access EXTRACT — read-only. Produces ONE json document for da02_classify.py.
#
#   tools/da02-historical-access/da02_extract_readonly.sh <out.json>
#
# Reads ids + timestamps (+ role names in audit_log.meta) only (never names, task titles, bodies or any encrypted column), from three databases, each in a
# READ ONLY transaction (default_transaction_read_only=on), exactly the pattern of scripts/meeting-validation-evidence.sh.
# It writes nothing to any database. It connects as the admin role because the data spans orgs (RLS would hide most of it). Treat <out.json> as personal data (pseudonymous user ids): keep it 0600, do not commit it,
# delete it when the review is done. Requires the operator to be allowed to `docker exec` into the postgres container.
set -euo pipefail
out="${1:?usage: $0 <out.json>}"; umask 077
PG="${PG_CONTAINER:-task-board-prod-postgres-1}"
q() { docker exec -e PGOPTIONS='-c default_transaction_read_only=on' "$PG" psql -U "${PGUSER_RO:-taskboard}" -d "$1" -X -A -t -v ON_ERROR_STOP=1 -c "$2"; }
tasks_json=$(q taskdb "
 SELECT json_build_object(
  'projects',  (SELECT coalesce(json_agg(json_build_object('id',id,'org_id',org_id,'created_by',created_by,'created_at',created_at,'channel_id',channel_id)),'[]') FROM projects),
  'tasks',     (SELECT coalesce(json_agg(json_build_object('id',t.id,'project_id',t.project_id,'sender_id',t.sender_id,'created_at',t.created_at,
                  'assignees',(SELECT coalesce(json_agg(a.assignee_id),'[]') FROM task_assignees a WHERE a.task_id=t.id))),'[]') FROM tasks t WHERE t.project_id IS NOT NULL),
  'schedules', (SELECT coalesce(json_agg(json_build_object('id',s.id,'project_id',s.project_id,'sender_id',s.sender_id,'created_at',s.created_at,
                  'assignees',to_json(s.assignee_ids))),'[]') FROM task_schedules s WHERE s.project_id IS NOT NULL))")
admins_json=$(q authdb "SELECT coalesce(json_agg(json_build_object('org_id',org_id,'user_id',user_id)),'[]')
                        FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE r.name = 'org_admin'" 2>/dev/null || echo '[]')
# Role history: the ONLY record of when someone became/ceased to be org_admin (user_roles has no timestamp). ids, time and role names only.
rolechg_json=$(q authdb "SELECT coalesce(json_agg(json_build_object('org_id',org_id,'user_id',target,'at',at,'from',meta->'from','to',meta->>'to')),'[]')
                         FROM audit_log WHERE action = 'member.role_changed' AND target IS NOT NULL" 2>/dev/null || echo '[]')
members_json=$(q messagingdb "SELECT coalesce(json_agg(json_build_object('channel_id',channel_id,'user_id',user_id,'joined_at',joined_at)),'[]')
                              FROM channel_members")
python3 - "$out" <<PY
import json,sys
d=json.loads('''$tasks_json''')
d['admins']=json.loads('''$admins_json''')
d['role_changes']=json.loads('''$rolechg_json''')
d['channel_members']=json.loads('''$members_json''')
json.dump(d,open(sys.argv[1],'w'))
PY
echo "wrote $out ($(stat -c %s "$out") bytes) — personal data, 0600"
