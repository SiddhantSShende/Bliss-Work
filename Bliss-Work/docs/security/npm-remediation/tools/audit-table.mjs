// usage: node audit-table.mjs <audit.json> <package-lock.json>
import fs from 'node:fs';
const [,, auditPath, lockPath] = process.argv;
const a = JSON.parse(fs.readFileSync(auditPath,'utf8'));
const lock = JSON.parse(fs.readFileSync(lockPath,'utf8')).packages;
const rank = {critical:4,high:3,moderate:2,low:1,info:0};
const rows=[];
for (const [n,v] of Object.entries(a.vulnerabilities)) {
  const advs = v.via.filter(x=>typeof x!=='string');
  const inst = v.nodes.map(p=>`${p.replace(/^.*node_modules\//,'')}@${lock[p]?.version??'?'}`);
  const dev = v.nodes.every(p=>lock[p]?.dev);
  rows.push({n, sev:v.severity, direct:v.isDirect, advs:advs.length, viaPkgs:[...new Set(v.via.filter(x=>typeof x==='string'))], inst:[...new Set(inst)], exposure: dev?'dev-only':'prod/runtime-reachable'});
}
rows.sort((x,y)=>rank[y.sev]-rank[x.sev]||x.n.localeCompare(y.n));
console.log('| Package | Severity | Direct? | Installed | Advisories | Via (propagated from) | Exposure |');
console.log('|---|---|---|---|---|---|---|');
for (const r of rows) console.log(`| ${r.n} | ${r.sev} | ${r.direct?'yes':'no'} | ${r.inst.join(', ')} | ${r.advs||'—'} | ${r.viaPkgs.join(', ')||'—'} | ${r.exposure} |`);
