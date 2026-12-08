// @electron/asar 4 (ESM, node>=22.12) consumed through CJS require() as app-builder-lib / electron-winstaller do
const { rootReq, req, ver } = require('./_r.cjs'); const fs = require('fs'), os = require('os'), path = require('path'); const assert = require('assert');
(async () => {
  const asar = req('node_modules/app-builder-lib', '@electron/asar');
  console.log('asar version', ver('@electron/asar'), 'named exports seen via require():', Object.keys(asar).filter(k=>k!=='default').join(','), 'default:', typeof asar.default);
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'asar4-')); const src = path.join(tmp, 'app'); fs.mkdirSync(path.join(src, 'sub'), { recursive: true });
  fs.writeFileSync(path.join(src, 'index.js'), 'x'); fs.writeFileSync(path.join(src, 'sub/y.txt'), 'y'); fs.writeFileSync(path.join(src, 'skip.log'), 'z');
  const out = path.join(tmp, 'app.asar');
  const create = asar.createPackageWithOptions || asar.default?.createPackageWithOptions;
  await create(src, out, { unpack: '*.log' });
  const list = (asar.listPackage || asar.default.listPackage)(out); console.log('list:', list.join(' '));
  assert(list.some(x => x.endsWith('index.js')));
  const buf = (asar.extractFile || asar.default.extractFile)(out, 'sub/y.txt'); assert.strictEqual(buf.toString(), 'y');
  assert(fs.existsSync(out + '.unpacked/skip.log'), 'unpack glob honoured');
  const ex = path.join(tmp, 'ex'); (asar.extractAll || asar.default.extractAll)(out, ex); assert(fs.existsSync(path.join(ex, 'sub/y.txt')));
  console.log('ASAR4 PROBE PASS'); fs.rmSync(tmp, { recursive: true, force: true });
})().catch(e => { console.error('ASAR4 PROBE FAIL', e); process.exit(1); });
