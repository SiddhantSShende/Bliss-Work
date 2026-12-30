// exceljs -> archiver 5 -> archiver-utils/zip-stream (glob 14 override): write/read round-trip + archiver-utils file.expand (the only glob call path)
const { rootReq, req, ver } = require('./_r.cjs'); const ExcelJS = rootReq('exceljs'); const assert = require('assert'); const fs = require('fs'), os = require('os'), path = require('path');
(async () => {
  const wb = new ExcelJS.Workbook(); const ws = wb.addWorksheet('Risks'); ws.columns = [{ header: 'id', key: 'id' }, { header: 'name', key: 'name' }];
  for (let i = 0; i < 5000; i++) ws.addRow({ id: i, name: 'Risk ' + i }); ws.getCell('A1').font = { bold: true };
  const buf = await wb.xlsx.writeBuffer(); // WRITE-ONLY (policy: exceljs may not READ office files outside services/doc-converter; scripts/check-no-office-readers.mjs):
  // verify the archive structurally instead of re-parsing it with an exceljs reader.
  assert.strictEqual(buf.subarray(0, 2).toString('latin1'), 'PK'); assert(buf.includes(Buffer.from('xl/worksheets/sheet1.xml')), 'worksheet part present in the zip central directory');
  // streaming writer also goes through archiver
  const tmp = path.join(os.tmpdir(), 'xl-' + process.pid + '.xlsx'); const sw = new ExcelJS.stream.xlsx.WorkbookWriter({ filename: tmp }); const s = sw.addWorksheet('S'); for (let i = 0; i < 2000; i++) s.addRow([i, 'x']).commit(); await sw.commit();
  { const b = fs.readFileSync(tmp); assert.strictEqual(b.subarray(0, 2).toString('latin1'), 'PK'); assert(b.includes(Buffer.from('xl/worksheets/sheet1.xml'))); } fs.unlinkSync(tmp);
  console.log('exceljs write/stream OK, xlsx bytes=', buf.length);
  // direct archiver-utils glob path (glob@14 via override)
  const au = rootReq('archiver-utils'); const d = fs.mkdtempSync(path.join(os.tmpdir(), 'au-')); fs.mkdirSync(d + '/n'); fs.writeFileSync(d + '/a.txt', '1'); fs.writeFileSync(d + '/n/b.txt', '2');
  const got = au.file.expand({ cwd: d }, ['**/*.txt']); console.log('archiver-utils file.expand ->', JSON.stringify(got)); assert(got.length === 2);
  console.log('archiver-utils version', ver('archiver-utils'), 'EXCELJS PROBE PASS');
})().catch(e => { console.error('EXCELJS PROBE FAIL', e); process.exit(1); });
