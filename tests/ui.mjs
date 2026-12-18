// Clicks through the dashboard like a person, in a headless browser, and
// checks what it shows: node tests/ui.mjs BROWSER SLOWFINDER
import { spawn, execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const [browserPath, slowfinder] = process.argv.slice(2);
const home = mkdtempSync(join(tmpdir(), 'slowfinder-ui-'));
const port = 7990 + Math.floor(Math.random() * 500);
let failed = 0;
const check = (ok, what, detail = '') => {
  console.log(`${ok ? 'ok  ' : 'FAIL'}  ${what}${ok ? '' : `  (${detail})`}`);
  if (!ok) failed++;
};

// The dashboard keeps its results in a folder of its own for this test.
const server = spawn(slowfinder, ['ui', '--port', String(port), '--no-open'], { env: { ...process.env, XDG_STATE_HOME: home } });
const link = await new Promise((ok, fail) => {
  let text = '';
  server.stdout.on('data', (d) => { const m = /http:\/\/\S+key=\w+/.exec(text += d); if (m) ok(m[0]); });
  server.on('exit', () => fail(new Error(`slowfinder ui stopped: ${text}`)));
});
const browser = spawn(browserPath, ['--headless=new', '--no-sandbox', '--remote-debugging-port=0', `--user-data-dir=${home}/browser`, '--no-first-run', 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] });
const ws = await new Promise((ok) => { let t = ''; browser.stderr.on('data', (d) => { const m = /ws:\/\/\S+/.exec(t += d); if (m) ok(m[0]); }); });
const tab = (await (await fetch(`http://127.0.0.1:${new URL(ws).port}/json`)).json()).find((t) => t.type === 'page');
const socket = new WebSocket(tab.webSocketDebuggerUrl);
await new Promise((ok) => (socket.onopen = ok));
let n = 0;
const waiting = new Map(), errors = [];
socket.onmessage = (m) => {
  m = JSON.parse(m.data);
  if (m.id) waiting.get(m.id)(m.result ?? m.error);
  else if (m.method === 'Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.exception?.description);
};
const send = (method, params = {}) => new Promise((ok) => { waiting.set(++n, ok); socket.send(JSON.stringify({ id: n, method, params })); });
const run = async (code) => (await send('Runtime.evaluate', { expression: `(async () => { ${code} })()`, awaitPromise: true, returnByValue: true })).result?.value;
const sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));
const until = async (code, seconds = 60) => {
  for (let i = 0; i < seconds * 10; i++) { if (await run(`return Boolean(${code})`)) return true; await sleep(100); }
  return false;
};
const text = (selector) => run(`return document.querySelector(${JSON.stringify(selector)})?.textContent ?? ''`);
const click = (selector) => run(`document.querySelector(${JSON.stringify(selector)}).click()`);
const type = (id, value) => run(`document.getElementById('${id}').value = ${JSON.stringify(value)}`);
const size = (width, height) => send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: width < 600 });
const newCheck = async (mode, first, second = '') => {
  await click('#new');
  await click(`[value=${mode}]`);
  await type('first', first);
  if (second) await type('second', second);
  await type('folder', process.cwd());
  const before = await run(`return document.querySelectorAll('.run').length`);
  await click('#go');
  return until(`document.querySelectorAll('.run').length > ${before} && document.querySelector('.top')`, 120);
};

try {
  await send('Runtime.enable');
  await size(1400, 900);
  await send('Page.navigate', { url: link });
  check(await until(`document.querySelector('h1')?.textContent === 'What do you want to know?'`), 'opens on the form');
  await click('#go');
  check(await until(`document.getElementById('problem').textContent`) && (await text('#problem')) === 'Say which program to run.', 'asks for a program');

  check(await newCheck('find', 'examples/wasted.py'), 'runs find');
  const found = await text('h1');
  check(/wasted\.py:14 takes \d+% of the CPU time/.test(found), 'names the slow line', found);
  check((await text('.code .hit')).includes('total += p.health'), 'highlights the slow line');

  check(await newCheck('wait', 'examples/process_bad.py'), 'runs wait');
  check(/process_bad\.py:6 spends \d+% of the time waiting/.test(await text('h1')), 'names the waiting line', await text('h1'));

  await type('search', 'wasted');
  await run(`document.getElementById('search').dispatchEvent(new Event('input'))`);
  check((await run(`return document.querySelectorAll('.run').length`)) === 1, 'search narrows the list');
  await type('search', '');
  await run(`document.getElementById('search').dispatchEvent(new Event('input'))`);

  await click('#new');
  await click('[value=wait]');
  await type('first', 'sleep 300');
  await type('folder', process.cwd());
  await click('#go');
  check(await until(`document.getElementById('clock')?.textContent >= '0:01'`), 'shows a clock while running');
  await click('#stop');
  check(await until(`document.getElementById('form')`), 'stop returns to the form');
  await sleep(500);
  let left = '';
  try { left = execFileSync('pgrep', ['-f', '^sleep 300$']).toString(); } catch {}
  check(left === '', 'stop ends the program', left);

  // A server never ends by itself: "Stop after" ends it, and the result still comes.
  await click('#new');
  await click('[value=wait]');
  await type('first', 'sleep 301');
  await type('folder', process.cwd());
  await type('option', '1');
  await click('#go');
  check(await until(`!document.getElementById('clock') && document.querySelector('.lead')`, 20), 'stop after ends a server');
  check((await text('.note')).includes('stopped before it ended'), 'says the program was stopped', await text('.note'));

  const runs = await run(`return document.querySelectorAll('.run').length`);
  await run(`[...document.querySelectorAll('.run')].find((b) => b.textContent.includes('wasted.py')).click()`);
  await click('#delete');
  check((await text('#delete')) === 'Delete for good?', 'delete asks first');
  await click('#delete');
  check(await until(`document.querySelectorAll('.run').length === ${runs - 1}`), 'delete removes the result');

  await size(400, 900);
  await run(`document.querySelector('.run').click()`);
  check((await run(`return document.documentElement.scrollWidth - innerWidth`)) <= 0, 'fits a phone screen');

  await send('Page.navigate', { url: link.replace(/key=\w+/, 'key=wrong') });
  check(await until(`document.querySelector('h1')?.textContent === 'This link is not valid'`), 'refuses a wrong key');
  check(errors.length === 0, 'no errors in the page', errors.join(' | '));
} finally {
  socket.close();
  browser.kill();
  server.kill();
  await sleep(200);
  rmSync(home, { recursive: true, force: true });
}
console.log(`${failed} failed`);
process.exit(failed ? 1 : 0);
