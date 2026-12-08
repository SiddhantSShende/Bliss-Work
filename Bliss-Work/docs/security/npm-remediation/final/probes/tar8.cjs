// tar 8: the call shapes used by node-gyp (extract w/ strip/filter/onwarn, file+stream) and app-builder-lib (create -> stream), plus traversal/symlink hardening
const { rootReq, root } = require('./_r.cjs');
const tar = rootReq('tar'); const fs = require('fs'); const os = require('os'); const path = require('path'); const { pipeline } = require('stream/promises');
const assert = require('assert');
(async () => {
  console.log('tar version', rootReq('tar/package.json').version, 'exports:', ['create','extract','list','c','x','t'].map(k=>k+':'+typeof tar[k]).join(' '));
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'tar8-'));
  const src = path.join(tmp, 'src'); fs.mkdirSync(path.join(src, 'nested/deep'), { recursive: true });
  fs.writeFileSync(path.join(src, 'a.txt'), 'A'); fs.writeFileSync(path.join(src, 'nested/deep/b.txt'), 'B');
  fs.symlinkSync('a.txt', path.join(src, 'link-ok'));
  // app-builder-lib archive.js shape: create(args, [dir]) -> stream piped to file
  const out = path.join(tmp, 'x.tgz');
  await tar.create({ file: out, gzip: true, cwd: tmp, portable: true }, ['src']);
  // node-gyp install.js shape A: extract({file, strip, filter, onwarn, cwd})
  const warns = []; const d1 = path.join(tmp, 'o1'); fs.mkdirSync(d1);
  await tar.extract({ file: out, strip: 1, filter: (p) => !p.endsWith('b.txt'), onwarn: (c, m) => warns.push(m), cwd: d1 });
  assert(fs.existsSync(path.join(d1, 'a.txt'))); assert(!fs.existsSync(path.join(d1, 'nested/deep/b.txt'))); assert(fs.lstatSync(path.join(d1, 'link-ok')).isSymbolicLink());
  // shape B (tar 8 replacement for the removed Node-stream extract): input: ReadableStream
  const d2 = path.join(tmp, 'o2'); fs.mkdirSync(d2);
  await tar.extract({ input: require('stream').Readable.toWeb(fs.createReadStream(out)), strip: 1, cwd: d2, onwarn: () => {} });
  assert.strictEqual(fs.readFileSync(path.join(d2, 'nested/deep/b.txt'), 'utf8'), 'B');
  console.log('create/extract(file)/extract(stream) with strip+filter+onwarn: OK');
  // security: hand-built malicious archives must NOT escape the extraction dir
  const mk = (name, type, linkpath, body = '') => { const h = Buffer.alloc(512); h.write(name, 0); h.write('0000644\0', 100); h.write('0000000\0', 108); h.write('0000000\0', 116); h.write(body.length.toString(8).padStart(11, '0') + '\0', 124); h.write('00000000000\0', 136); h.write('        ', 148); h.write(type, 156); if (linkpath) h.write(linkpath, 157); h.write('ustar\0', 257); h.write('00', 263); let s = 0; for (const b of h) s += b; h.write(s.toString(8).padStart(6, '0') + '\0 ', 148); const pad = Buffer.alloc((512 - (body.length % 512)) % 512); return Buffer.concat([h, Buffer.from(body), pad]); };
  const evilDir = path.join(tmp, 'evil'); fs.mkdirSync(evilDir); const victim = path.join(tmp, 'escaped.txt');
  const cases = {
    'path-traversal file': Buffer.concat([mk('../escaped.txt', '0', '', 'pwn'), Buffer.alloc(1024)]),
    'absolute path file': Buffer.concat([mk(victim, '0', '', 'pwn'), Buffer.alloc(1024)]),
    'symlink then write-through': Buffer.concat([mk('s', '2', '..'), mk('s/escaped.txt', '0', '', 'pwn'), Buffer.alloc(1024)]),
  };
  for (const [n, buf] of Object.entries(cases)) {
    const f = path.join(tmp, 'evil.tar'); fs.writeFileSync(f, buf); const w = [];
    try { await tar.extract({ file: f, cwd: evilDir, onwarn: (c, m) => w.push(c + ':' + m) }); } catch (e) { w.push('threw:' + e.message); }
    assert(!fs.existsSync(victim), 'ESCAPED via ' + n); console.log(`${n}: contained (${w.length ? w[0].slice(0, 70) : 'no warn'})`);
  }
  fs.rmSync(tmp, { recursive: true, force: true }); console.log('TAR8 PROBE PASS');
})().catch(e => { console.error('TAR8 PROBE FAIL', e); process.exit(1); });
