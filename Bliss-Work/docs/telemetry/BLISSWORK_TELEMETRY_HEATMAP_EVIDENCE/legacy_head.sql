-- HEAD behaviour (jsonb by_hour keyed on START hour), literal rows, tz IST to show allocation logic
WITH ev(org_id,user_id,occurred_at,duration_ms) AS (VALUES
 (1,1,TIMESTAMPTZ '2026-12-01 09:00+05:30',3600000),
 (1,1,TIMESTAMPTZ '2026-12-01 11:45+05:30',9000000),
 (1,2,TIMESTAMPTZ '2026-12-01 08:30+05:30',3600000)),
day_rows AS (SELECT org_id,user_id,duration_ms ms, EXTRACT(HOUR FROM occurred_at AT TIME ZONE 'Asia/Kolkata')::int AS hour FROM ev)
SELECT user_id, jsonb_object_agg(hour::text, ms) by_hour FROM (SELECT org_id,user_id,hour,SUM(ms) ms FROM day_rows GROUP BY 1,2,3) h GROUP BY org_id,user_id ORDER BY 1;
