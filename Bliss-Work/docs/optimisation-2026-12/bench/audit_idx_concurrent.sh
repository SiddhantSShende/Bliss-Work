#!/usr/bin/env bash
# T7.5/T7.6: audit_log_org_seq_desc created CONCURRENTLY under live audit-style write load, vs plain CREATE INDEX,
# the migration-0045 no-op afterwards, the invalid-index trap, and rollback. Disposable PG17 on an --internal network.
set -u
HERE=$(cd "$(dirname "$0")/../../.." && pwd)            # Bliss-Work/ (app root)
MIG=$HERE/services/auth-svc/migrations/0045_audit_log_last_row_index.sql
DOWN=$HERE/services/auth-svc/rollback/0045_audit_log_last_row_index_down.sql
N=bw-aidx-$$; NET=$N-net; WD=$(mktemp -d); trap 'docker rm -f -v $N >/dev/null 2>&1; docker network rm $NET >/dev/null 2>&1; rm -rf $WD' EXIT
docker network create --internal $NET >/dev/null
docker run -d --name $N --network $NET --tmpfs /var/lib/postgresql/data:rw,size=3g -e POSTGRES_PASSWORD=x postgres:17-alpine -c fsync=off -c synchronous_commit=off -c shared_buffers=256MB -c max_wal_size=2GB >/dev/null
for i in $(seq 1 40); do docker exec $N pg_isready -U postgres >/dev/null 2>&1 && [ "$(docker logs $N 2>&1 | grep -c 'ready to accept')" -ge 2 ] && break; sleep 1; done
P="docker exec -i $N psql -U postgres -v ON_ERROR_STOP=1 -q -X"
$P <<'SQL'
CREATE TABLE schema_migrations (filename text PRIMARY KEY, checksum text, applied_at timestamptz DEFAULT now());
INSERT INTO schema_migrations(filename, checksum) VALUES ('0045_audit_log_last_row_index.sql','x');
CREATE TABLE audit_log (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), org_id uuid NOT NULL, actor_id uuid, action text NOT NULL, target text, meta jsonb, at timestamptz NOT NULL DEFAULT now(), prev_hash bytea, entry_hash bytea, seq bigint, hash_version smallint NOT NULL DEFAULT 1);
CREATE INDEX idx_audit_log_org_chain ON audit_log (org_id, id);
CREATE UNIQUE INDEX audit_log_org_seq ON audit_log (org_id, seq) WHERE seq IS NOT NULL;
INSERT INTO audit_log (org_id, action, target, meta, prev_hash, entry_hash, seq, hash_version)
SELECT '00000000-0000-0000-0000-000000000001','auth.login','u'||g,jsonb_build_object('k',g),decode(md5(g::text)||md5(g::text),'hex'),decode(md5(g::text)||md5(g::text),'hex'),g,2 FROM generate_series(1,1000000) g;
INSERT INTO audit_log (org_id, action, target, meta, prev_hash, entry_hash, seq, hash_version)
SELECT ('00000000-0000-0000-0000-'||lpad(o::text,12,'0'))::uuid,'auth.login','u','{}',decode(md5(g::text)||md5(g::text),'hex'),decode(md5(g::text)||md5(g::text),'hex'),g,2 FROM generate_series(2,9) o, generate_series(1,5000) g;
VACUUM ANALYZE audit_log;
SQL
# write_audit-shaped transaction: per-org advisory lock, "last row" lookup, insert
cat > $WD/w.sql <<'SQL'
\set o random(1,9)
\set s random(10000000,2000000000000)
BEGIN;
SELECT pg_advisory_xact_lock(:o);
SELECT seq, entry_hash FROM audit_log WHERE org_id = ('00000000-0000-0000-0000-'||lpad(:o::text,12,'0'))::uuid ORDER BY seq DESC NULLS LAST, id DESC LIMIT 1;
INSERT INTO audit_log (org_id, action, target, meta, prev_hash, entry_hash, seq, hash_version) VALUES (('00000000-0000-0000-0000-'||lpad(:o::text,12,'0'))::uuid,'x','t','{}',decode(md5(:s::text)||md5(:s::text),'hex'),decode(md5(:s::text)||md5(:s::text),'hex'),:s,2);
END;
SQL
docker cp $WD/w.sql $N:/w.sql >/dev/null
analyze() { # $1=label $2=ddl_start $3=ddl_end ; reads /tmp/pgb log in container
  docker exec $N sh -c 'cat /pgb/pgbench_log* 2>/dev/null' > $WD/log.txt
  python3 -I - "$1" "$2" "$3" $WD/log.txt <<'PY'
import sys
label,s,e,f=sys.argv[1],float(sys.argv[2]),float(sys.argv[3]),sys.argv[4]
rows=[]
for l in open(f):
    p=l.split()
    if len(p)<6 or p[2]=="skipped": continue
    lat=int(p[2])/1000.0; end=int(p[4])+int(p[5])/1e6; rows.append((end-lat/1000.0,end,lat))
def stats(sel):
    l=sorted(x[2] for x in sel)
    if not l: return "n=0"
    return "n=%d p50=%.1fms p99=%.1fms max=%.1fms"%(len(l),l[len(l)//2],l[int(len(l)*.99)-1],l[-1])
during=[r for r in rows if r[1]>=s and r[0]<=e]; before=[r for r in rows if r[1]<s]; after=[r for r in rows if r[0]>e]
dur=max(e-s,1e-9)
print("  [%s] DDL window %.2fs | before: %s | DURING: %s (%.0f tps) | after: %s"%(label,e-s,stats(before),stats(during),len(during)/dur,stats(after)))
PY
}
run_load() { # $1=label ; $2=ddl command ; runs pgbench 30s w/ 8 clients, fires ddl at t=10s
  docker exec $N sh -c 'rm -rf /pgb; mkdir /pgb' 
  docker exec -d $N sh -c 'cd /pgb && pgbench -U postgres -n -c 8 -j 2 -T 30 -f /w.sql -l postgres > /pgb/out.txt 2>&1'
  sleep 10; local s=$(date +%s.%N)
  eval "$2"; local rc=$?; local e=$(date +%s.%N)
  sleep 22; echo "  [$1] ddl exit=$rc"; analyze "$1" $s $e; docker exec $N sh -c 'tail -n 8 /pgb/out.txt' | grep -E "tps|failed" | head -3
}
Q="SELECT indexrelid::regclass AS idx, indisvalid, indisready FROM pg_index WHERE indexrelid = 'audit_log_org_seq_desc'::regclass"
echo "=== A. baseline (no DDL) under write load, no desc index"
run_load baseline "sleep 1"
echo "=== B. CREATE INDEX CONCURRENTLY under load"
run_load concurrently "$P -c 'CREATE INDEX CONCURRENTLY IF NOT EXISTS audit_log_org_seq_desc ON audit_log (org_id, seq DESC NULLS LAST, id DESC);'"
$P -c "$Q"
echo "=== B2. migration 0045 applied the way app/db.py does (one transaction) afterwards => must be a no-op"
$P -1 -f - < $MIG 2>&1 | head -3; $P -c "SELECT count(*) AS desc_indexes FROM pg_indexes WHERE indexname='audit_log_org_seq_desc'"
echo "=== C. plain CREATE INDEX (what the runner does if not pre-created) under load, for contrast"
$P -c "DROP INDEX audit_log_org_seq_desc;"
run_load plain "$P -1 -f - < $MIG"
echo "=== D. rollback (down file) under load, then re-apply"
run_load down "$P -1 -f - < $DOWN"
$P -c "SELECT count(*) AS desc_indexes_after_down FROM pg_indexes WHERE indexname='audit_log_org_seq_desc'" -c "SELECT count(*) AS schema_migrations_row_after_down FROM schema_migrations WHERE filename='0045_audit_log_last_row_index.sql'"
echo "=== D2. DROP INDEX CONCURRENTLY variant under load (index re-created first)"
$P -c "CREATE INDEX audit_log_org_seq_desc ON audit_log (org_id, seq DESC NULLS LAST, id DESC);"
run_load drop_concurrently "$P -c 'DROP INDEX CONCURRENTLY IF EXISTS audit_log_org_seq_desc;'"
echo "=== E. invalid-index trap: cancel CREATE INDEX CONCURRENTLY mid-build, then run 0045 again"
( $P -c "CREATE INDEX CONCURRENTLY audit_log_org_seq_desc ON audit_log (org_id, seq DESC NULLS LAST, id DESC);" 2>&1 | head -2 ) &
for i in $(seq 1 100); do sleep 0.1; pid=$($P -At -c "SELECT pid FROM pg_stat_activity WHERE query ILIKE 'CREATE INDEX CONCURRENTLY%' AND pid<>pg_backend_pid() LIMIT 1"); [ -n "$pid" ] && break; done
sleep 0.4; $P -At -c "SELECT pg_cancel_backend($pid)"; wait
$P -c "$Q"
echo "--- 0045 re-applied while an INVALID index of that name exists:"
$P -1 -f - < $MIG 2>&1 | head -3
$P -c "$Q"
echo "--- does the planner use the invalid index?"
$P -At -c "EXPLAIN SELECT seq, entry_hash FROM audit_log WHERE org_id='00000000-0000-0000-0000-000000000001' ORDER BY seq DESC NULLS LAST, id DESC LIMIT 1" | head -4
echo "--- remedy: DROP INDEX CONCURRENTLY, then CREATE INDEX CONCURRENTLY, then 0045 no-op"
$P -c "DROP INDEX CONCURRENTLY audit_log_org_seq_desc;" -c "CREATE INDEX CONCURRENTLY audit_log_org_seq_desc ON audit_log (org_id, seq DESC NULLS LAST, id DESC);" -c "ANALYZE audit_log;"
$P -c "$Q"
$P -At -c "EXPLAIN SELECT seq, entry_hash FROM audit_log WHERE org_id='00000000-0000-0000-0000-000000000001' ORDER BY seq DESC NULLS LAST, id DESC LIMIT 1" | head -3
