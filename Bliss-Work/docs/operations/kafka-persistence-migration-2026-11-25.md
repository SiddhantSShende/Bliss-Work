# Kafka persistence migration — 2026-11-25/26

## Problem
The single-broker KRaft Kafka (`apache/kafka:3.9.0`) wrote its log directory, including the
KRaft metadata log (`__cluster_metadata-0`), to the image default `/tmp/kafka-logs`, which is the
container's writable layer. The `kafkadata` named volume mounted at `/var/lib/kafka/data` was
empty. Recreating or removing the container therefore destroyed every topic, offset and consumer
group (see `production-kafka-consumer-incident-2026-11-20.md`).

## Change
`docker-compose.prod.yml`, `kafka` service:

- `KAFKA_LOG_DIRS: /var/lib/kafka/data` — log dir and KRaft metadata now live on the volume.
- `CLUSTER_ID: 5L6g3nShT-eMCtK--X86sw` — pinned. This is the image default and what the existing
  data was formatted with (`meta.properties`). A mismatch makes the broker refuse to start.

**Never start this service against an empty `kafkadata`.** The image's `setup` step would format a
brand-new cluster (same cluster id, no topics) and the platform would silently lose its history.

## Procedure that was used (offline, consistent)
1. Record topics, partition end/start offsets and consumer groups (`kafka-topics.sh`,
   `kafka-get-offsets.sh --time -1/-2`, `kafka-consumer-groups.sh`).
2. `docker stop -t 120 task-board-prod-kafka-1` — clean shutdown (exit 143, orderly log). Copying a
   live broker's log files is NOT safe; only copy after a clean stop.
3. `docker cp task-board-prod-kafka-1:/tmp/kafka-logs/. - > kafka-logs-clean-stop.tar` and
   `sha256sum` it.
4. Extract into the volume as root with numeric ownership (uid/gid 1000 = `appuser`):
   `tar -xpf - --numeric-owner -C /data` in a throwaway container mounting `task-board-prod_kafkadata`.
   Refuse if `/data` is not empty.
5. Compare a per-file sha256 manifest of the tarball against the volume (1037 files, identical).
6. `docker commit` the stopped container to `task-board-archive/kafka-premigration:20261125`
   (compose removes the old container on recreate; this keeps its filesystem).
7. Recreate only Kafka: `docker compose ... up -d --no-build --no-deps kafka` using the same file
   set and `IMAGE_TAG` as the last deploy (`.deploy/last-good`, `.deploy/rust-active`).
8. Verify: log says `Log directory /var/lib/kafka/data is already formatted`; 12 topics with
   unchanged topic ids; start offsets identical; every end offset >= pre-stop; groups rejoin.

## Verification results
- Same topic ids, 173 partitions, start offsets identical, no end offset decreased.
- Survived an (unplanned, clean) VM reboot at 2026-11-26 04:42 UTC and a later controlled
  `docker restart` with no loss.

## Rollback
Evidence and backups are in `/home/blisswork/backups/resource-limits-2026-11-25/kafka/`
(tarball + sha256, per-file manifests, before/after offsets and topic descriptions).

To restore the pre-migration data into a fresh/empty volume:
1. `docker stop task-board-prod-kafka-1`
2. Verify `sha256sum -c kafka-logs-clean-stop.tar.sha256`.
3. Empty the volume contents (only if you intend to replace them), then
   `docker run --rm -i --user root --entrypoint sh -v task-board-prod_kafkadata:/data apache/kafka:3.9.0 -c 'tar -xpf - --numeric-owner -C /data' < kafka-logs-clean-stop.tar`
4. `docker start task-board-prod-kafka-1`.

The same files also exist inside the retained image `task-board-archive/kafka-premigration:20261125`
(`/tmp/kafka-logs`). Note that restoring the 2026-11-25 snapshot discards everything produced after it.

## Also fixed in the same pass
- Compose no longer sets container memory/CPU limits (except the intentional `doc-converter`
  sandbox limits). See the audit report.
