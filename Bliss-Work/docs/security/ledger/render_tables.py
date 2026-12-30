#!/usr/bin/env python3
"""Render ledger summary tables (markdown) from the CSV. Usage: render_tables.py <csv> -> stdout."""
import csv, sys, collections
rows = list(csv.DictReader(open(sys.argv[1])))
STAT = ['FIXED_TESTED','FIXED_NOT_TESTED','FALSE_POSITIVE_VERIFIED','DUPLICATE_VERIFIED','NOT_REPRODUCIBLE','ACCEPTED_RISK_APPROVED','BLOCKED_EXTERNAL','IN_PROGRESS','REOPENED','OPEN']
present = [s for s in STAT if any(r['status'] == s for r in rows)]
md = []
def table(h, data):
    md.append('| ' + ' | '.join(h) + ' |'); md.append('|' + '|'.join('---' for _ in h) + '|')
    for r in data: md.append('| ' + ' | '.join(str(x).replace('|', '/') for x in r) + ' |')
    md.append('')
kinds = sorted({r['kind'] for r in rows})
cnt = lambda f: sum(1 for r in rows if f(r))
md.append('### A. Totals by record kind and status\n')
table(['Kind', 'Records'] + present, [[k, cnt(lambda r: r['kind'] == k)] + [cnt(lambda r: r['kind'] == k and r['status'] == s) for s in present] for k in kinds] + [['**All**', len(rows)] + [cnt(lambda r: r['status'] == s) for s in present]])
md.append('### B. SAST records: severity x status\n')
sev = ['high', 'medium', 'low', 'unknown']
table(['Severity', 'Records'] + present, [[v, cnt(lambda r: r['kind'] == 'SAST' and r['severity'] == v)] + [cnt(lambda r: r['kind'] == 'SAST' and r['severity'] == v and r['status'] == s) for s in present] for v in sev])
md.append('### C. SAST records still OPEN, by severity / engine / path bucket (top 20)\n')
c = collections.Counter((r['severity'], r['engine'], r['category']) for r in rows if r['kind'] == 'SAST' and r['status'] == 'OPEN')
table(['Severity', 'Engine', 'Path bucket', 'OPEN records'], [[a, b, cc, n] for (a, b, cc), n in c.most_common(20)])
md.append('### D. SCA records (AxeBOM) grouped by component\n')
g = collections.OrderedDict()
for r in rows:
    if r['kind'] == 'SCA': k = (r['category'], r['status'], r['basis']); g[k] = g.get(k, 0) + 1
table(['Component', 'Advisories', 'Status', 'Basis'], [[k[0], n, k[1], k[2]] for k, n in g.items()])
md.append('### E. Advisories found only by the independent OSV scan\n')
g = collections.OrderedDict()
for r in rows:
    if r['kind'] == 'SCA-OSV':
        pk, ver = r['category'].rsplit('@', 1); k = (pk, ver, r['status'], r['basis']); g[k] = g.get(k, 0) + 1
table(['Package', 'Version scanned', 'Advisories', 'Status', 'Basis'], [[k[0], k[1], n, k[2], k[3]] for k, n in g.items()])
md.append('### F. Findings discovered by this programme (kind NEW)\n')
table(['Id', 'Finding', 'Status', 'Basis'], [[r['id'], r['category'], r['status'], r['basis']] for r in rows if r['kind'] == 'NEW'])
print('\n'.join(md))
