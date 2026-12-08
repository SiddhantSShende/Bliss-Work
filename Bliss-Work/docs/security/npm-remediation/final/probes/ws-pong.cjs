// ws patched lines (6.2.7 / 7.5.14 / 8.23.1): functional regression probe - connect, ping/pong, echo, clean close, reconnect (the pong-flood fix itself is delivered by the version bump)
const { rootReq, root, ver } = require('./_r.cjs'); const { createRequire } = require('module'); const assert = require('assert');
const P = (d) => root + '/node_modules/' + d + '/node_modules/ws/package.json'; const targets = { '8.x (root)': root + '/node_modules/ws/package.json', '7.x (metro)': P('metro'), '7.x (react-native)': P('react-native'), '7.x (metro-config)': P('metro-config'), '7.x (@react-native/dev-middleware)': P('@react-native/dev-middleware'), '7.x (react-devtools-core)': P('react-devtools-core'), '6.x (cli-server-api)': P('@react-native-community/cli-server-api') };
(async () => {
  for (const [label, spec] of Object.entries(targets)) {
    const WS = createRequire(spec)('./'); const ver = JSON.parse(require('fs').readFileSync(spec,'utf8')).version; const Server = WS.Server || WS.WebSocketServer;
    const srv = new Server({ port: 0, host: '127.0.0.1' }); await new Promise(r => srv.on('listening', r)); const port = srv.address().port;
    srv.on('connection', (s) => s.on('message', (m) => s.send('echo:' + m)));
    const open = () => new Promise((res, rej) => { const c = new WS('ws://127.0.0.1:' + port); c.on('open', () => res(c)); c.on('error', rej); });
    let c = await open(); const pong = new Promise(r => c.on('pong', r)); c.ping(); await pong;
    const msg = await new Promise(r => { c.once('message', r); c.send('hi'); }); assert.strictEqual(String(msg), 'echo:hi');
    await new Promise(r => { c.on('close', r); c.close(1000); });
    c = await open(); c.close(); // reconnect after close
    await new Promise(r => c.on('close', r)); srv.close();
    console.log(`ws ${ver} [${label}]: connect, ping/pong, echo, close, reconnect OK`);
  }
  console.log('WS PROBE PASS');
})().catch(e => { console.error('WS PROBE FAIL', e); process.exit(1); });
