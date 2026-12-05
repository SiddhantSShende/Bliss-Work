import importlib.util, sys
from datetime import datetime, timezone, timedelta
from zoneinfo import ZoneInfo

spec = importlib.util.spec_from_file_location("reconcile", "/home/blisswork/projects/Bliss-Work/Bliss-Work/services/telemetry-svc/app/reconcile.py")
m = importlib.util.module_from_spec(spec); sys.modules["reconcile"] = m; spec.loader.exec_module(m)

IST = ZoneInfo("Asia/Kolkata")
cases = [("9:00-10:00", (9, 0), (10, 0)), ("9:30-10:30", (9, 30), (10, 30)), ("11:45-14:15", (11, 45), (14, 15)),
         ("18:00-19:00", (18, 0), (19, 0)), ("8:30-9:30", (8, 30), (9, 30))]
def ms(dt): return int(dt.timestamp() * 1000)
for label, a, b in cases:
    s = datetime(2026, 12, 1, a[0], a[1], tzinfo=IST); e = datetime(2026, 12, 1, b[0], b[1], tzinfo=IST)
    seg = [m.Segment(ms(s), ms(e), "ACTIVE", "cursor_primary", 90)]
    for tzname in ("Asia/Kolkata", "UTC"):
        t = m.summarize(seg, tzname)
        print(f"{label:12s} tz={tzname:13s} ->", {h: round(v / 60000) for h, v in enumerate(t.by_hour) if v}, "(min per hour bucket)")
# DST-free but half-hour offset: does hourly bucket in IST handle :30 offset?
