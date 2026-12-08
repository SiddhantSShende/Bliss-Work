// cross-spawn, fast-xml-parser, node-forge, minimatch, terser behaviour probes (Linux host; Windows-specific cross-spawn paths cannot execute here)
const { rootReq, ver } = require('./_r.cjs'); const assert = require('assert');
(async () => {
  // cross-spawn: argument passing, quotes/backslashes, non-plain command names, exit codes
  const cs = rootReq('cross-spawn'); const v = ver('cross-spawn');
  const r1 = cs.sync(process.execPath, ['-e', 'console.log(JSON.stringify(process.argv.slice(1)))', 'a b', 'q"uote', 'back\\slash\\', '$(echo pwn)', ';echo pwn']); assert.strictEqual(r1.status, 0);
  assert.deepStrictEqual(JSON.parse(String(r1.stdout)), ['a b', 'q"uote', 'back\\slash\\', '$(echo pwn)', ';echo pwn']);
  const r2 = cs.sync('definitely-not-a-command-xyz', []); assert(r2.error && r2.error.code === 'ENOENT');
  const r3 = cs.sync(process.execPath, ['-e', 'process.exit(7)']); assert.strictEqual(r3.status, 7);
  console.log(`cross-spawn ${v}: argv passthrough (quotes, trailing backslash, shell metachars), ENOENT, exit code OK`);
  // fast-xml-parser
  const { XMLParser, XMLValidator } = rootReq('fast-xml-parser'); const fv = ver('fast-xml-parser');
  const p = new XMLParser({ ignoreAttributes: false }); const o = p.parse('<a x="1"><b>t</b><b>u</b></a>'); assert.deepStrictEqual(o, { a: { '@_x': '1', b: ['t', 'u'] } });
  assert.strictEqual(XMLValidator.validate('<a><b></a>') === true, false); assert.strictEqual(XMLValidator.validate('<a><b/></a>'), true);
  const big = '<r>' + Array.from({ length: 50000 }, (_, i) => `<i id="${i}">v${i}</i>`).join('') + '</r>'; let t = Date.now(); assert.strictEqual(p.parse(big).r.i.length, 50000); const tp = Date.now() - t;
  const evil = '<a ' + 'x="1" '.repeat(20000) + '>'; t = Date.now(); XMLValidator.validate(evil); const te = Date.now() - t;
  const evil2 = '<a>' + '<![CDATA['.repeat(1) + 'x'.repeat(200000); t = Date.now(); XMLValidator.validate(evil2); const te2 = Date.now() - t;
  console.log(`fast-xml-parser ${fv}: parse/validate/malformed OK; 50k-element doc ${tp}ms; 20k-attr hostile validate ${te}ms; unterminated CDATA ${te2}ms`); assert(te < 3000 && te2 < 3000 && tp < 5000);
  // node-forge
  const forge = rootReq('node-forge'); const nv = ver('node-forge');
  const { privateKey, publicKey } = forge.pki.rsa.generateKeyPair({ bits: 2048, e: 0x10001 }); const md = forge.md.sha256.create(); md.update('payload', 'utf8'); const sig = privateKey.sign(md);
  const md2 = forge.md.sha256.create(); md2.update('payload', 'utf8'); assert(publicKey.verify(md2.digest().bytes(), sig)); const md3 = forge.md.sha256.create(); md3.update('tampered', 'utf8'); assert(!publicKey.verify(md3.digest().bytes(), sig));
  const cert = forge.pki.createCertificate(); cert.publicKey = publicKey; cert.serialNumber = '01'; cert.validity.notBefore = new Date(Date.now() - 1e3); cert.validity.notAfter = new Date(Date.now() + 1e9); const at = [{ name: 'commonName', value: 'probe.local' }]; cert.setSubject(at); cert.setIssuer(at); cert.sign(privateKey, forge.md.sha256.create());
  const pem = forge.pki.certificateToPem(cert); const back = forge.pki.certificateFromPem(pem); assert(back.verify(back)); assert.strictEqual(back.subject.getField('CN').value, 'probe.local');
  const ed = forge.pki.ed25519.generateKeyPair(); const m = Buffer.from('msg'); const es = forge.pki.ed25519.sign({ message: m, privateKey: ed.privateKey }); assert(forge.pki.ed25519.verify({ message: m, signature: es, publicKey: ed.publicKey }));
  assert(!forge.pki.ed25519.verify({ message: Buffer.from('msg2'), signature: es, publicKey: ed.publicKey }));
  console.log(`node-forge ${nv}: RSA sign/verify (+tamper reject), self-signed cert PEM round-trip + verify, Ed25519 sign/verify (+tamper reject) OK`);
  // minimatch
  const { minimatch } = rootReq('minimatch'); const mv = ver('minimatch');
  assert(minimatch('src/a/b.ts', 'src/**/*.ts')); assert(!minimatch('src/a/b.js', 'src/**/*.ts')); assert(minimatch('.hidden', '*', { dot: true })); assert(!minimatch('.hidden', '*')); assert(minimatch('a/b/c.test.tsx', '**/*.{test,spec}.{ts,tsx}')); assert(minimatch('foo.js', '*.JS', { nocase: true })); assert(minimatch('a', '!b'));
  assert.strictEqual(minimatch.escape('a*b?c[d]'), 'a\\*b\\?c\\[d\\]'); assert(minimatch('a*b?c[d]', minimatch.escape('a*b?c[d]'))); assert(!minimatch('aXbYcd', minimatch.escape('a*b?c[d]')));
  const lw = '*a'.repeat(300) + '*'; let t0 = Date.now(); minimatch('a'.repeat(50), lw); const tm = Date.now() - t0;
  console.log(`minimatch ${mv}: file/glob patterns, dot/nocase/negation/braces, escape() round-trip OK; 600-wildcard compile+match ${tm}ms`); assert(tm < 3000);
  // terser
  const terser = rootReq('terser'); const tv = ver('terser');
  const res = await terser.minify({ 'a.js': 'function add(first, second){ return first + second }\nconsole.log(add(1,2));' }, { sourceMap: true, compress: true, mangle: true });
  assert(res.code.length < 80 && res.map); const mp = JSON.parse(typeof res.map === 'string' ? res.map : JSON.stringify(res.map)); assert.deepStrictEqual(mp.sources, ['a.js']);
  const res2 = await terser.minify({ 'a.js': 'var a=1;' }, { sourceMap: { includeSources: false } }); assert(!JSON.parse(res2.map).sourcesContent);
  console.log(`terser ${tv}: minify+mangle+sourcemap OK (sourcesContent omitted unless includeSources)`);
  console.log('MISC PROBE PASS');
})().catch(e => { console.error('MISC PROBE FAIL', e); process.exit(1); });
