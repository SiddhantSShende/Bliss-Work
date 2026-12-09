#!/usr/bin/env bash
# GO-01 follow-up probe (round 4): can `call_participants` (and its sibling metadata tables) be tightened at the DATABASE layer by the
# application role alone?  Disposable Postgres 17, --network none, nothing persists, no production anything.
#   bash docs/bug-audit-2026-12/proposals/GO-01_call_participants_probe.sh
# Experiments (each prints PASS/FAIL against the stated expectation):
#   A  naive policy on call_participants that asks "am I on the roster?" by querying call_participants
#   B  the same question hidden in a SECURITY DEFINER function owned by the application role (messaging_user)
#   C  the same function owned by a NOLOGIN BYPASSRLS helper role (creatable only by a superuser, i.e. a DBA step)
set -uo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
MIG="$REPO/services/messaging-svc/migrations"
N="bwlab-gopart-$$"; pass=0; fail=0
cleanup() { docker rm -f "$N" >/dev/null 2>&1 || true; }; trap cleanup EXIT
docker run -d --rm --name "$N" --network none --tmpfs /var/lib/postgresql/data:rw,size=256m -e POSTGRES_PASSWORD=x postgres:17-alpine -c fsync=off >/dev/null
for i in $(seq 1 60); do docker exec "$N" pg_isready -U postgres >/dev/null 2>&1 && [ "$(docker logs "$N" 2>&1 | grep -c 'ready to accept')" -ge 2 ] && break; sleep 1; done
su()  { docker exec -i "$N" psql -U postgres -d m -qAt -v ON_ERROR_STOP=1 "$@"; }
app() { docker exec -i "$N" psql -U messaging_user -d m -qAt -v ON_ERROR_STOP=1 "$@"; }
docker exec "$N" psql -U postgres -qc "CREATE ROLE messaging_user LOGIN NOSUPERUSER NOBYPASSRLS" >/dev/null
docker exec "$N" psql -U postgres -qc "CREATE DATABASE m OWNER messaging_user" >/dev/null
for f in $(ls "$MIG"/*.sql | sort); do (echo "select set_config('app.bypass_rls','on',false);"; cat "$f") | app -f - >/dev/null || { echo "migration $f failed"; exit 1; }; done
ORG=11111111-1111-1111-1111-111111111111; HOST=aaaaaaaa-0000-0000-0000-000000000001; GUEST=aaaaaaaa-0000-0000-0000-000000000002; COL=aaaaaaaa-0000-0000-0000-000000000003
OTHERORG=22222222-2222-2222-2222-222222222222; OTHER=bbbbbbbb-0000-0000-0000-000000000001; CALL=cccccccc-0000-0000-0000-000000000001
app <<SQL >/dev/null
select set_config('app.bypass_rls','on',false);
INSERT INTO calls (id, org_id, kind, title, created_by, scheduled_at, status) VALUES ('$CALL','$ORG','MEETING','board','$HOST', now(), 'ENDED');
INSERT INTO call_participants (call_id,user_id,org_id,role) VALUES ('$CALL','$HOST','$ORG','HOST'),('$CALL','$GUEST','$ORG','PARTICIPANT');
SQL
as() { # as <org> <user> "<sql>" -> prints count
  app -c "BEGIN; select set_config('app.org_id','$1',true), set_config('app.user_id','$2',true); $3; ROLLBACK;" 2>&1 | grep -v '^$' | grep -v '^t' | tail -1; }
count() { app -c "BEGIN; select set_config('app.org_id','$1',true) is not null, set_config('app.user_id','$2',true) is not null; select count(*) from call_participants; ROLLBACK;" 2>&1 | tail -1; }
check() { if [ "$2" = "$3" ]; then echo "PASS - $1: $2"; pass=$((pass+1)); else echo "FAIL - $1: got '$2', want '$3'"; fail=$((fail+1)); fi; }
echo "== baseline (0053 as shipped): call_participants policy is ORG-scoped"
check "colleague sees roster rows of a meeting they are not in" "$(count $ORG $COL)" 2
check "foreign org sees none" "$(count $OTHERORG $OTHER)" 0

echo "== A. naive self-referencing policy"
su <<SQL >/dev/null
DROP POLICY IF EXISTS call_participant_access ON call_participants;
CREATE POLICY naive ON call_participants USING (
  current_setting('app.bypass_rls', true) = 'on' OR user_id = NULLIF(current_setting('app.user_id', true),'')::uuid
  OR EXISTS (SELECT 1 FROM call_participants me WHERE me.call_id = call_participants.call_id AND me.user_id = NULLIF(current_setting('app.user_id', true),'')::uuid));
SQL
out="$(app -c "BEGIN; select set_config('app.org_id','$ORG',true), set_config('app.user_id','$HOST',true); select count(*) from call_participants; ROLLBACK;" 2>&1)"
check "A: Postgres rejects it" "$(echo "$out" | grep -c 'infinite recursion')" 1
su -c "DROP POLICY naive ON call_participants" >/dev/null

echo "== B. SECURITY DEFINER function owned by the application role"
su <<SQL >/dev/null
CREATE FUNCTION bw_on_roster_b(p_call uuid) RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public AS
 \$\$ SELECT EXISTS (SELECT 1 FROM call_participants WHERE call_id = p_call AND user_id = NULLIF(current_setting('app.user_id', true),'')::uuid) \$\$;
ALTER FUNCTION bw_on_roster_b(uuid) OWNER TO messaging_user;
CREATE POLICY defb ON call_participants USING (current_setting('app.bypass_rls', true) = 'on' OR user_id = NULLIF(current_setting('app.user_id', true),'')::uuid OR bw_on_roster_b(call_id));
SQL
outH="$(app -c "BEGIN; select set_config('app.org_id','$ORG',true), set_config('app.user_id','$HOST',true); select count(*) from call_participants; ROLLBACK;" 2>&1 | tail -1)"
outC="$(app -c "BEGIN; select set_config('app.org_id','$ORG',true), set_config('app.user_id','$COL',true); select count(*) from call_participants; ROLLBACK;" 2>&1 | tail -3 | tr '\n' ' ')"
echo "   B raw outcome, roster member: $outH | uninvolved colleague: $(echo "$outC" | cut -c1-110)"
# Observed on PG17: B does NOT recurse (uuid equality is leakproof, so `call_id = X AND user_id = me` is applied before the policy qual and
# the inner query returns only rows that already satisfy `user_id = me`). Probe whether that holds under every plan shape, because a
# policy that is safe only for some plans is not a control.
check "B: roster member is served" "$outH" 2
check "B: uninvolved member sees nothing and does not error (default plan)" "$(echo "$outC" | grep -c -i 'recursion\|stack depth')" 0
for setting in "enable_indexscan=off; SET LOCAL enable_bitmapscan=off" "enable_seqscan=off" "enable_indexscan=off; SET LOCAL enable_bitmapscan=off; SET LOCAL enable_indexonlyscan=off"; do
  o="$(app -c "BEGIN; SET LOCAL $setting; select set_config('app.org_id','$ORG',true), set_config('app.user_id','$COL',true); select count(*) from call_participants; ROLLBACK;" 2>&1 | tail -1)"
  check "B under planner setting [$setting]: colleague count" "$(echo "$o" | grep -c -i 'recursion\|stack depth\|ERROR')" 0
done
su -c "DROP POLICY defb ON call_participants; DROP FUNCTION bw_on_roster_b(uuid)" >/dev/null

echo "== C. function owned by a NOLOGIN BYPASSRLS helper (DBA-created)"
su <<SQL >/dev/null
CREATE ROLE bw_rls_helper NOLOGIN BYPASSRLS;
GRANT SELECT ON call_participants TO bw_rls_helper; GRANT USAGE ON SCHEMA public TO bw_rls_helper;
CREATE FUNCTION bw_on_roster(p_call uuid) RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public AS
 \$\$ SELECT EXISTS (SELECT 1 FROM call_participants WHERE call_id = p_call AND user_id = NULLIF(current_setting('app.user_id', true),'')::uuid) \$\$;
ALTER FUNCTION bw_on_roster(uuid) OWNER TO bw_rls_helper;
GRANT EXECUTE ON FUNCTION bw_on_roster(uuid) TO messaging_user;
CREATE POLICY call_participant_access ON call_participants USING (current_setting('app.bypass_rls', true) = 'on' OR user_id = NULLIF(current_setting('app.user_id', true),'')::uuid OR bw_on_roster(call_id));
SQL
check "C: roster member sees co-participants" "$(count $ORG $GUEST)" 2
check "C: uninvolved same-org colleague sees none" "$(count $ORG $COL)" 0
check "C: foreign org sees none" "$(count $OTHERORG $OTHER)" 0
check "C: helper has BYPASSRLS but the application role does not" "$(su -c "select rolbypassrls from pg_roles where rolname='messaging_user'")" f
echo "pass=$pass fail=$fail"; [ "$fail" = 0 ]
