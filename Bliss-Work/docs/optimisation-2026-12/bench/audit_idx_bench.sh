#!/usr/bin/env bash
# Disposable PG17 (internal net, tmpfs): audit_log last-row query before/after audit_log_org_seq_desc.
set -u
N=bw-bench-pg-$$; NET=$N-net; trap 'docker rm -f -v $N >/dev/null 2>&1; docker network rm $NET >/dev/null 2>&1' EXIT
docker network create --internal $NET >/dev/null
docker run -d --name $N --network $NET --tmpfs /var/lib/postgresql/data:rw,size=2g -e POSTGRES_PASSWORD=x postgres:17-alpine -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c shared_buffers=256MB -c max_wal_size=2GB >/dev/null
for i in $(seq 1 40); do docker exec $N pg_isready -U postgres >/dev/null 2>&1 && [ $(docker logs $N 2>&1 | grep -c "ready to accept") -ge 2 ] && break; sleep 1; done
P="docker exec -i $N psql -U postgres -v ON_ERROR_STOP=1 -q"
$P <<'SQL'
CREATE TABLE audit_log (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), org_id uuid NOT NULL, actor_id uuid, action text NOT NULL, target text, meta jsonb, at timestamptz NOT NULL DEFAULT now(), prev_hash bytea, entry_hash bytea, seq bigint, hash_version smallint NOT NULL DEFAULT 1);
CREATE INDEX idx_audit_log_org_chain ON audit_log (org_id, id);
CREATE UNIQUE INDEX audit_log_org_seq ON audit_log (org_id, seq) WHERE seq IS NOT NULL;
CREATE UNIQUE INDEX uq_audit_log_file_event ON audit_log (org_id, (meta ->> 'eventId')) WHERE meta ->> 'eventId' IS NOT NULL;
INSERT INTO audit_log (org_id, action, target, meta, prev_hash, entry_hash, seq, hash_version)
SELECT '00000000-0000-0000-0000-000000000001', 'auth.login', 'u'||g, jsonb_build_object('k', g), decode(md5(g::text)||md5(g::text),'hex'), decode(md5((g+1)::text)||md5((g+1)::text),'hex'), g, 2 FROM generate_series(1,1000000) g;
INSERT INTO audit_log (org_id, action, target, meta, prev_hash, entry_hash, seq, hash_version)
SELECT ('00000000-0000-0000-0000-'||lpad(o::text,12,'0'))::uuid, 'auth.login', 'u', '{}', decode(md5(g::text)||md5(g::text),'hex'), decode(md5(g::text)||md5(g::text),'hex'), g, 2 FROM generate_series(2,41) o, generate_series(1,5000) g;
VACUUM ANALYZE audit_log;
SQL
Q="SELECT seq, entry_hash FROM audit_log WHERE org_id = '00000000-0000-0000-0000-000000000001' ORDER BY seq DESC NULLS LAST, id DESC LIMIT 1"
run() { for i in 1 2 3 4 5; do $P -c "EXPLAIN (ANALYZE, BUFFERS) $Q" | grep -E "Execution Time" ; done; $P -c "EXPLAIN (ANALYZE, BUFFERS) $Q" | grep -E "Parallel|Sort Method|Index Scan|Seq Scan|Index Only" | head -4; }
echo "=== BEFORE"; run
$P -c "CREATE INDEX audit_log_org_seq_desc ON audit_log (org_id, seq DESC NULLS LAST, id DESC);" -c "ANALYZE audit_log;"
echo "=== AFTER"; run
$P -c "SELECT pg_size_pretty(pg_relation_size('audit_log_org_seq_desc')) AS new_index_size, pg_size_pretty(pg_relation_size('audit_log')) AS heap;"
echo "=== insert cost, 100k rows into the big org (3 alternating trials each)"
ins() { $P -c "\\timing on" -c "INSERT INTO audit_log (org_id, action, target, meta, prev_hash, entry_hash, seq, hash_version) SELECT '00000000-0000-0000-0000-000000000001','x','t','{}', decode(md5(g::text)||md5(g::text),'hex'), decode(md5(g::text)||md5(g::text),'hex'), $1+g, 2 FROM generate_series(1,100000) g;" | grep -E "^Time"; }
base=2000000
for t in 1 2 3; do echo -n "with index:    "; ins $base; base=$((base+200000)); done
$P -c "DROP INDEX audit_log_org_seq_desc;"
for t in 1 2 3; do echo -n "without index: "; ins $base; base=$((base+200000)); done
