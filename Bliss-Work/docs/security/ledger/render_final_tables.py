#!/usr/bin/env python3
"""Final reconciliation tables from the ledger CSV: python3 render_final_tables.py <csv>."""
import csv, sys, re, collections
rows = list(csv.DictReader(open(sys.argv[1])))
ST = ['FIXED_TESTED','FIXED_NOT_TESTED','FALSE_POSITIVE_VERIFIED','DUPLICATE_VERIFIED','NOT_REPRODUCIBLE','ACCEPTED_RISK_APPROVED','BLOCKED_EXTERNAL','IN_PROGRESS','REOPENED','OPEN']
present = [s for s in ST if any(r['status'] == s for r in rows)]
def table(title, h, data):
    print(f'### {title}\n'); print('| ' + ' | '.join(h) + ' |'); print('|' + '|'.join('---' for _ in h) + '|')
    for r in data: print('| ' + ' | '.join(str(x).replace('|', '/') for x in r) + ' |')
    print()
cnt = lambda f: sum(1 for r in rows if f(r))
table('Totals by record kind', ['Kind', 'Records'] + present, [[k, cnt(lambda r: r['kind']==k)] + [cnt(lambda r: r['kind']==k and r['status']==s) for s in present] for k in sorted({r['kind'] for r in rows})] + [['**All**', len(rows)] + [cnt(lambda r: r['status']==s) for s in present]])
sev = ['critical','high','medium','moderate','low','unknown']
table('Per severity (all kinds)', ['Severity','Records'] + present, [[v, cnt(lambda r: r['severity']==v)] + [cnt(lambda r: r['severity']==v and r['status']==s) for s in present] for v in sev if cnt(lambda r: r['severity']==v)])
def svc(p):
    p = p.replace('Bliss-Work/', '', 1)
    m = re.match(r'(services|rust-services)/([^/]+)', p)
    if m: return ('py/go ' if m.group(1) == 'services' else 'rust ') + m.group(2)
    m = re.match(r'(apps|packages|infra|scripts|tools|docs|loadtest|\.github)/?([^/]*)', p)
    if m: return m.group(1) + ('/' + m.group(2) if m.group(1) in ('apps', 'packages') and m.group(2) else '')
    return 'repo root / other'
by = collections.defaultdict(collections.Counter)
for r in rows: by[svc(r['path'])][r['status']] += 1
table('Per service / area', ['Area','Records'] + present, [[k, sum(v.values())] + [v.get(s, 0) for s in present] for k, v in sorted(by.items(), key=lambda kv: -sum(kv[1].values()))])
