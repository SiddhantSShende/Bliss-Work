// End-to-end node-gyp `install` against a local dist mirror: stream-download path (patched for tar 8), --tarball path, and checksum-mismatch rejection.
const { rootReq, root } = require('./_r.cjs'); const tar = rootReq('tar'); const http = require('http'); const fs = require('fs'), os = require('os'), path = require('path'), crypto = require('crypto'); const { execFileSync, spawnSync } = require('child_process'); const assert = require('assert');
(async () => {
  const V = '22.22.1'; const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'ngyp-')); const src = path.join(tmp, 'pkg', 'node-v' + V); fs.mkdirSync(path.join(src, 'include/node/sub'), { recursive: true });
  fs.writeFileSync(path.join(src, 'include/node/node.h'), '// h'); fs.writeFileSync(path.join(src, 'include/node/sub/v8.h'), '// v8'); fs.writeFileSync(path.join(src, 'common.gypi'), '{}'); fs.writeFileSync(path.join(src, 'include/node/ignored.txt'), 'x');
  const tgz = path.join(tmp, `node-v${V}-headers.tar.gz`); await tar.create({ file: tgz, gzip: true, cwd: path.join(tmp, 'pkg') }, ['node-v' + V]);
  const sha = crypto.createHash('sha256').update(fs.readFileSync(tgz)).digest('hex'); let badSums = false;
  const srv = http.createServer((q, r) => { if (q.url.endsWith('SHASUMS256.txt')) r.end(`${badSums ? '0'.repeat(64) : sha}  node-v${V}-headers.tar.gz\n`); else if (q.url.endsWith('headers.tar.gz')) r.end(fs.readFileSync(tgz)); else { r.statusCode = 404; r.end(); } });
  await new Promise(r => srv.listen(0, '127.0.0.1', r)); const url = `http://127.0.0.1:${srv.address().port}`;
  const bin = path.join(root, 'node_modules/node-gyp/bin/node-gyp.js');
  const run = (args, dev) => new Promise(res => { const { spawn } = require('child_process'); const c = spawn(process.execPath, [bin, 'install', `--target=${V}`, `--devdir=${dev}`, ...args]); let o = '', e = ''; c.stdout.on('data', d => o += d); c.stderr.on('data', d => e += d); const t = setTimeout(() => c.kill(), 60000); c.on('close', code => { clearTimeout(t); res({ status: code, stdout: o, stderr: e }); }); });
  const check = (dev) => { const d = path.join(dev, V); assert(fs.existsSync(path.join(d, 'include/node/node.h')), 'node.h'); assert(fs.existsSync(path.join(d, 'include/node/sub/v8.h')), 'sub/v8.h'); assert(fs.existsSync(path.join(d, 'common.gypi')), 'common.gypi'); assert(!fs.existsSync(path.join(d, 'include/node/ignored.txt')), 'non-header filtered'); assert(fs.readFileSync(path.join(d, 'installVersion'), 'utf8').trim().length > 0); };
  // 1. download path (the patched branch), strip:1 + filter + checksum verify
  let dev = path.join(tmp, 'dev1'); let r = await run([`--dist-url=${url}`], dev); console.log('download path exit', r.status, (r.stderr || '').split('\n').filter(l => /ERR|error/i.test(l)).slice(0, 3).join(' | ')); assert.strictEqual(r.status, 0, r.stderr); check(dev); console.log('1. download (stream->tmp file->tar8 extract) + SHA256 verify: OK');
  // 2. --tarball path
  dev = path.join(tmp, 'dev2'); r = await run([`--tarball=${tgz}`, `--dist-url=${url}`], dev); assert.strictEqual(r.status, 0, r.stderr); check(dev); console.log('2. --tarball local file path: OK');
  // 3. checksum mismatch must be rejected and nothing left installed
  badSums = true; dev = path.join(tmp, 'dev3'); r = await run([`--dist-url=${url}`], dev); assert.notStrictEqual(r.status, 0); assert(/checksum/i.test(r.stderr), r.stderr); assert(!fs.existsSync(path.join(dev, V, 'include/node/node.h'))); console.log('3. tampered SHASUMS256 -> install rejected, nothing installed: OK');
  // 4. temp download dir cleaned up
  const left = fs.readdirSync(os.tmpdir()).filter(n => n.startsWith('node-gyp-dl-') || n.startsWith('node-gyp-tmp-')); console.log('4. leftover temp dirs:', left.length); assert.strictEqual(left.length, 0);
  srv.close(); fs.rmSync(tmp, { recursive: true, force: true }); console.log('NODE-GYP PROBE PASS');
})().catch(e => { console.error('NODE-GYP PROBE FAIL', e.message); process.exit(1); });
