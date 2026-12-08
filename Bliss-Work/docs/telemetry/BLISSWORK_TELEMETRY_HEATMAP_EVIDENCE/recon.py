"""Independent reconciliation of one member's stored activity_intervals (read-only dump).
Own implementation: per-device tier precedence, then state rank; never adds overlapping time.
Usage: python3 -I recon.py ivs.csv
"""
import csv, sys
from datetime import datetime, timedelta, timezone

IST = timezone(timedelta(hours=5, minutes=30))
TIER = {"cursor_primary": 0, "legacy_os": 1, "legacy_renderer": 2, "server_derived": 3}
RANK = {"ACTIVE": 0, "FOCUS": 0, "MEETING": 1, "AWAY": 2, "IDLE": 3, "DISCONNECTED": 5, "UNKNOWN": 6}


def load(path):
    out = []
    for r in csv.reader(open(path)):
        src, st, reason, s, e, dev, _ = r
        out.append((src, st, reason, int(s), int(e), dev))
    return out


def timeline(ivs, w0, w1):
    """list of (start,end,state) for [w0,w1): per instant best tier, then best state rank (single device)."""
    pts = {w0, w1}
    clipped = []
    for src, st, reason, s, e, dev in ivs:
        s, e = max(s, w0), min(e, w1)
        if e > s:
            clipped.append((src, st, s, e))
            pts.add(s); pts.add(e)
    pts = sorted(pts)
    clipped.sort(key=lambda x: x[2])
    segs = []
    active = []
    j = 0
    for a, b in zip(pts, pts[1:]):
        # intervals covering [a,b)
        cov = [c for c in clipped if c[2] <= a and c[3] >= b]
        if not cov:
            continue
        best = min(TIER.get(c[0], 9) for c in cov)
        grp = [c for c in cov if TIER.get(c[0], 9) == best]
        st = min(grp, key=lambda c: RANK.get(c[1], 9))[1]
        label = "ACTIVE" if st in ("ACTIVE", "FOCUS") else st
        if segs and segs[-1][1] == a and segs[-1][2] == label:
            segs[-1] = (segs[-1][0], b, label)
        else:
            segs.append((a, b, label))
    return segs


def split(segs, tz, slot_ms, state="ACTIVE"):
    """allocate segment overlap into local slots of slot_ms; returns {slot_start_local_ms_since_midnight: ms}"""
    off = int(tz.utcoffset(None).total_seconds() * 1000) if hasattr(tz, "utcoffset") else 0
    buckets = {}
    for a, b, st in segs:
        if st != state:
            continue
        t = a
        while t < b:
            local = t + off
            slot = (local % 86_400_000) // slot_ms
            boundary = (local // slot_ms + 1) * slot_ms - off
            step = min(b, boundary) - t
            buckets[slot] = buckets.get(slot, 0) + step
            t += step
    return buckets


def day_win(d, tz):
    s = datetime(d.year, d.month, d.day, tzinfo=tz)
    return int(s.timestamp() * 1000), int((s + timedelta(days=1)).timestamp() * 1000)


def h(ms):
    return round(ms / 3.6e6, 3)


if __name__ == "__main__":
    ivs = load(sys.argv[1])
    from datetime import date
    for label, tz in (("UTC", timezone.utc), ("IST", IST)):
        print(f"===== day boundaries / buckets in {label}")
        tot = dict(active=0, idle=0, away=0, cap=0, in_work=0, out_work=0)
        for d in [date(2026, 11, 30) + timedelta(days=i) for i in range(6)]:
            w0, w1 = day_win(d, tz)
            segs = timeline(ivs, w0, w1)
            by = {}
            for a, b, st in segs:
                by[st] = by.get(st, 0) + (b - a)
            cap = sum(by.values())
            hourly = split(segs, tz, 3_600_000)
            half = split(segs, tz, 1_800_000)
            # working window 09:00-19:00 IST regardless of the day-boundary tz: use absolute instants
            ist_h = split(segs, IST, 3_600_000)
            inw = sum(v for k, v in ist_h.items() if 9 <= k < 19)
            outw = by.get("ACTIVE", 0) - inw
            print(f"{d} {d.strftime('%a')}: captured={h(cap)} active={h(by.get('ACTIVE',0))} idle={h(by.get('IDLE',0))} away={h(by.get('AWAY',0))} "
                  f"| active 9-19 IST(abs)={h(inw)} outside={h(outw)}")
            print("   hourly(local " + label + "): " + " ".join(f"{k}:{h(v)}" for k, v in sorted(hourly.items())))
            print("   half-hr(local " + label + "): " + " ".join(f"{k/2:g}:{h(v)}" for k, v in sorted(half.items())))
            tot["active"] += by.get("ACTIVE", 0); tot["idle"] += by.get("IDLE", 0); tot["away"] += by.get("AWAY", 0)
            tot["cap"] += cap; tot["in_work"] += inw; tot["out_work"] += outw
        print("TOTAL", {k: h(v) for k, v in tot.items()})
