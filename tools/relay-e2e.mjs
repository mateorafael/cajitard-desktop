// Desktop ↔ relay end-to-end, all local (workerd via `wrangler dev --local`, no account, nothing deployed):
// pair the desktop with a one-time code, a fake supplier posts a signed e-CF and an ACECF, the desktop answers with its signed ARECF.
// Usage: node tools/relay-e2e.mjs [path/to/cajitard-relay]   (needs `cargo build --no-default-features --example relay_e2e`)
import { spawn } from 'node:child_process';
import { createRequire } from 'node:module';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os'; import { join, resolve } from 'node:path';
import assert from 'node:assert/strict';
import readline from 'node:readline';
const relayRepo = resolve(process.argv[2] || '../cajitard-relay');
const require = createRequire(join(relayRepo, 'test/x.js'));
const { testCert, sign, sampleEcf, multipart } = require('./helpers.js');
const PORT = 8890 + Math.floor(Math.random() * 100), B = `http://127.0.0.1:${PORT}`, ADMIN = 'local-dev-only-secret', RNC = '131234567';
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const admin = (p, body) => fetch(B + '/admin/' + p, { method: 'POST', headers: { 'x-admin-secret': ADMIN, 'content-type': 'application/json' }, body: JSON.stringify(body) });
const postXml = (url, xml) => { const m = multipart(xml); return fetch(url, { method: 'POST', headers: m.headers, body: m.body }); };
const state = mkdtempSync(join(tmpdir(), 'wrangler-state-'));
const wr = spawn('npx', ['wrangler', 'dev', '--local', '--ip', '127.0.0.1', '--port', String(PORT), '--persist-to', state, '--var', 'ARECF_TIMEOUT_MS:5000', '--show-interactive-dev-session=false'],
  { cwd: join(relayRepo, 'worker'), stdio: ['ignore', 'ignore', 'inherit'], detached: true, env: { ...process.env, WRANGLER_SEND_METRICS: 'false' } });
let app;
const cleanup = () => { try { process.kill(-wr.pid, 'SIGTERM'); } catch {} try { app?.kill(); } catch {} rmSync(state, { recursive: true, force: true }); };
try {
  let up = false; for (let i = 0; i < 120 && !up; i++) { try { up = (await fetch(B + '/healthz')).ok; } catch {} if (!up) await sleep(500); }
  assert.ok(up, 'wrangler dev did not start');
  assert.equal((await admin('tenant', { rnc: RNC, name: 'Colmado Prueba' })).status, 200);
  const { code } = await (await admin('pair-code', { rnc: RNC })).json();
  app = spawn(resolve('target/debug/examples/relay_e2e'), [B, code, RNC], { stdio: ['pipe', 'pipe', 'inherit'] });
  const lines = []; let waiters = [];
  readline.createInterface({ input: app.stdout }).on('line', (l) => { console.log('  desktop:', l); lines.push(l); waiters.forEach((w) => w()); });
  const waitFor = async (re, ms = 20000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { const l = lines.find((x) => re.test(x)); if (l) return l; await new Promise((r) => { waiters.push(r); setTimeout(r, 250); }); } throw new Error('timeout waiting for ' + re); };
  const paired = await waitFor(/^PAIRED/);
  assert.equal(paired, `PAIRED ${RNC} ${B}/t/${RNC}/testecf/fe/recepcion/api/ecf`); console.log('ok 1 pairing code → token + DGII URLs');
  await waitFor(/^STATE Online/); console.log('ok 2 desktop WebSocket online');
  const r = await postXml(`${B}/t/${RNC}/testecf/fe/recepcion/api/ecf`, sign(sampleEcf({ encf: 'E310000000077' }), 'ECF', testCert('Proveedor')));
  const body = await r.text();
  assert.equal(r.status, 200, body); assert.match(body, /<ARECF/); assert.match(body, /<eNCF>E310000000077<\/eNCF>/); assert.match(body, /<Estado>0<\/Estado>/); assert.match(body, /<Signature/);
  console.log('ok 3 supplier e-CF → desktop signed ARECF (Estado 0) returned synchronously');
  const acecf = `<ACECF><DetalleAprobacionComercial><Version>1.0</Version><RNCEmisor>${RNC}</RNCEmisor><eNCF>E310000000001</eNCF><FechaEmision>30-10-2026</FechaEmision><MontoTotal>100.00</MontoTotal><RNCComprador>101672919</RNCComprador><Estado>1</Estado></DetalleAprobacionComercial></ACECF>`;
  assert.equal((await postXml(`${B}/t/${RNC}/testecf/fe/aprobacioncomercial/api/ecf`, acecf)).status, 200);
  await sleep(1500);
  app.stdin.write('stop\n');
  const res = JSON.parse((await waitFor(/^RESULT/)).slice(7));
  assert.deepEqual(res, { received: 1, acecf: 1, encf: 'E310000000077', estado: 0 });
  console.log('ok 4 desktop stored the e-CF and the ACECF');
  console.log('relay e2e: 4/4 passed');
  cleanup(); process.exit(0);
} catch (e) { console.error('relay e2e FAILED:', e.message); cleanup(); process.exit(1); }
