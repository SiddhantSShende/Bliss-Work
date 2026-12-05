-- uncommitted working-tree 'hours' CTE copied verbatim (TZ='UTC'), fed literal rows
WITH ev(org_id,user_id,occurred_at,duration_ms) AS (VALUES
 (1,1,TIMESTAMPTZ '2026-12-01 03:30+00',3600000),
 (1,1,TIMESTAMPTZ '2026-12-01 06:15+00',9000000),
 (1,2,TIMESTAMPTZ '2026-12-01 03:00+00',3600000)),
day_rows AS (SELECT org_id,user_id,COALESCE(duration_ms,0) AS ms, duration_ms, occurred_at FROM ev)
SELECT org_id, user_id, jsonb_object_agg(bucket_hour::text, overlap_ms) AS by_hour
  FROM (
  SELECT org_id,user_id,bucket_hour,occurred_at,duration_ms, CASE 
          WHEN bucket_hour = EXTRACT(HOUR FROM occurred_at AT TIME ZONE 'UTC')::int
              AND bucket_hour = EXTRACT(HOUR FROM ((occurred_at + INTERVAL '1 millisecond' * duration_ms) AT TIME ZONE 'UTC'))::int
              THEN COALESCE(duration_ms, 0)
          WHEN bucket_hour = EXTRACT(HOUR FROM occurred_at AT TIME ZONE 'UTC')::int
              THEN (60000 - EXTRACT(MINUTE FROM occurred_at AT TIME ZONE 'UTC')::int * 1000)
          WHEN bucket_hour = EXTRACT(HOUR FROM ((occurred_at + INTERVAL '1 millisecond' * duration_ms) AT TIME ZONE 'UTC'))::int
              THEN (EXTRACT(MINUTE FROM ((occurred_at + INTERVAL '1 millisecond' * duration_ms) AT TIME ZONE 'UTC'))::int * 1000)
          ELSE 60000
      END AS overlap_ms FROM (SELECT org_id,user_id,occurred_at,duration_ms,
      (generate_series(
          EXTRACT(HOUR FROM occurred_at AT TIME ZONE 'UTC')::int,
          EXTRACT(HOUR FROM ((occurred_at + INTERVAL '1 millisecond' * duration_ms) AT TIME ZONE 'UTC'))::int
      )) AS bucket_hour
  FROM day_rows) g
  ) sub
GROUP BY org_id, user_id;
