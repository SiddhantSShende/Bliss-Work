// usage: node lockdiff.mjs old-lock new-lock   -> markdown-ish listing of changes
import fs from 'node:fs';
const [,, o, n] = process.argv;
const A = JSON.parse(fs.readFileSync(o,'utf8')).packages, B = JSON.parse(fs.readFileSync(n,'utf8')).packages;
const nm = p => p.replace(/^.*node_modules\//,'') || '(root)';
const out = {changed:[], added:[], removed:[]};
for (const [p,v] of Object.entries(B)) {
  if (!p) continue;
  if (!A[p]) out.added.push(`${nm(p)}@${v.version}  [${p}]`);
  else if (A[p].version !== v.version) out.changed.push(`${nm(p)}: ${A[p].version} -> ${v.version}  [${p}]`);
}
for (const [p,v] of Object.entries(A)) if (p && !B[p]) out.removed.push(`${nm(p)}@${v.version}  [${p}]`);
for (const k of ['changed','added','removed']) { console.log(`## ${k} (${out[k].length})`); out[k].sort().forEach(x=>console.log(' - '+x)); }
