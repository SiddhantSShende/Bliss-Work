const { createRequire } = require('node:module'); const fs = require('node:fs'); const path = require('node:path');
const root = process.env.VERIFY_TREE || '/home/blisswork/npm-remediation-verify/Bliss-Work';
const rootReq = createRequire(root + '/package.json');
const ver = (spec, from) => JSON.parse(fs.readFileSync(path.join(path.dirname((from ? createRequire(root + '/' + from + '/package.json') : rootReq).resolve(spec)).replace(/(node_modules\/(?:@[^/]+\/)?[^/]+).*$/, '$1'), 'package.json'), 'utf8')).version;
module.exports = { rootReq, root, ver, req: (from, m) => createRequire(root + '/' + from + '/package.json')(m) };
