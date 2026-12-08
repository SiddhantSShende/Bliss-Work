import csv
from datetime import datetime, timedelta, timezone
IST=timezone(timedelta(hours=5,minutes=30))
rows=[(r[0],r[1],r[2],int(r[3]),int(r[4])) for r in csv.reader(open('ivs.csv'))]
def merge(iv):
    iv=sorted(iv); out=[]
    for s,e in iv:
        if out and s<=out[-1][1]: out[-1][1]=max(out[-1][1],e)
        else: out.append([s,e])
    return out
# per-source overlap within the same source+state (duplicates / overlaps)
for src in ('cursor_primary','legacy_os','legacy_renderer'):
    for st in ('ACTIVE','IDLE','AWAY'):
        iv=[(s,e) for a,b,_,s,e in rows if a==src and b==st]
        if not iv: continue
        raw=sum(e-s for s,e in iv); un=sum(e-s for s,e in merge(iv))
        print(f"{src:16s}{st:7s} n={len(iv):5d} raw={raw/3.6e6:7.3f}h union={un/3.6e6:7.3f}h overlap_within_source={ (raw-un)/60000:6.2f} min")
# gaps inside each IST day between cursor_primary observations (any state) from first ACTIVE to last ACTIVE
byday={}
for a,b,_,s,e in rows:
    if a!='cursor_primary': continue
    d=datetime.fromtimestamp(s/1000,IST).date()
    byday.setdefault(d,[]).append((s,e))
print()
for d in sorted(byday):
    m=merge(byday[d]); first,last=m[0][0],m[-1][1]
    covered=sum(e-s for s,e in m); span=last-first
    gaps=[(m[i][1],m[i+1][0]) for i in range(len(m)-1) if m[i+1][0]-m[i][1]>0]
    big=[(g0,g1) for g0,g1 in gaps if g1-g0>=60000]
    f=lambda t: datetime.fromtimestamp(t/1000,IST).strftime('%H:%M')
    print(f"{d} IST first={f(first)} last={f(last)} span={span/3.6e6:.2f}h covered(any cursor state)={covered/3.6e6:.2f}h unobserved gaps>=1min: n={len(big)} total={sum(g1-g0 for g0,g1 in big)/60000:.1f}min", [ (f(a),f(b)) for a,b in big][:6])
