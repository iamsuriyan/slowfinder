// Records the demo video and screenshots of the dashboard, in a headless
// browser: node docs/demo.mjs BROWSER SLOWFINDER
// Writes docs/demo.mp4, docs/find.png and docs/prove.png. Needs ffmpeg.
import { spawn, execFileSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const [browserPath, slowfinder] = process.argv.slice(2);
const home = mkdtempSync(join(tmpdir(), 'slowfinder-demo-'));
const frames = join(home, 'frames');
mkdirSync(frames);
const port = 7990 + Math.floor(Math.random() * 500);

const server = spawn(slowfinder, ['ui', '--port', String(port), '--no-open'], { env: { ...process.env, XDG_STATE_HOME: home } });
const link = await new Promise((ok, fail) => {
  let text = '';
  server.stdout.on('data', (d) => { const m = /http:\/\/\S+key=\w+/.exec(text += d); if (m) ok(m[0]); });
  server.on('exit', () => fail(new Error(`slowfinder ui stopped: ${text}`)));
});
const browser = spawn(browserPath, ['--headless=new', '--no-sandbox', '--remote-debugging-port=0', `--user-data-dir=${home}/browser`, '--no-first-run', '--hide-scrollbars', 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] });
const ws = await new Promise((ok) => { let t = ''; browser.stderr.on('data', (d) => { const m = /ws:\/\/\S+/.exec(t += d); if (m) ok(m[0]); }); });
const tab = (await (await fetch(`http://127.0.0.1:${new URL(ws).port}/json`)).json()).find((t) => t.type === 'page');
const socket = new WebSocket(tab.webSocketDebuggerUrl);
await new Promise((ok) => (socket.onopen = ok));

let n = 0;
const waiting = new Map(), shots = [];
socket.onmessage = (m) => {
  m = JSON.parse(m.data);
  if (m.id) waiting.get(m.id)(m.result ?? m.error);
  else if (m.method === 'Page.screencastFrame') {
    const file = join(frames, `${String(shots.length).padStart(5, '0')}.jpg`);
    writeFileSync(file, Buffer.from(m.params.data, 'base64'));
    shots.push({ file, at: m.params.metadata.timestamp });
    send('Page.screencastFrameAck', { sessionId: m.params.sessionId });
  }
};
const send = (method, params = {}) => new Promise((ok) => { waiting.set(++n, ok); socket.send(JSON.stringify({ id: n, method, params })); });
const run = async (code) => (await send('Runtime.evaluate', { expression: `(async () => { ${code} })()`, awaitPromise: true, returnByValue: true })).result?.value;
const sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));
const until = async (code, seconds = 120) => {
  for (let i = 0; i < seconds * 10; i++) { if (await run(`return Boolean(${code})`)) return true; await sleep(100); }
  throw new Error(`gave up waiting for ${code}`);
};
const click = (selector) => run(`document.querySelector(${JSON.stringify(selector)}).click()`);
// Types like a person, so the video shows it.
const type = async (id, value) => {
  await run(`document.getElementById('${id}').value = ''`);
  for (let i = 1; i <= value.length; i++) {
    await run(`const e = document.getElementById('${id}'); e.value = ${JSON.stringify(value.slice(0, i))}; e.dispatchEvent(new Event('input'))`);
    await sleep(45);
  }
};
const glide = async (selector) => {
  await run(`document.querySelector(${JSON.stringify(selector)}).scrollIntoView({ behavior: 'smooth', block: 'start' })`);
  await sleep(1600);
};
const screenshot = async (file) => {
  const { data } = await send('Page.captureScreenshot', { format: 'png' });
  writeFileSync(file, Buffer.from(data, 'base64'));
};
const check = async (mode, first, second = '') => {
  await click('#new');
  await sleep(500);
  await click(`[value=${mode}]`);
  await sleep(600);
  await type('first', first);
  if (second) await type('second', second);
  await run(`document.getElementById('folder').value = ${JSON.stringify(process.cwd())}`);
  await sleep(500);
  await click('#go');
  await until(`document.querySelector('.top')`);
  await sleep(2500);
};

try {
  await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 760, deviceScaleFactor: 1, mobile: false });
  await send('Page.navigate', { url: link });
  await until(`document.querySelector('h1')?.textContent === 'What do you want to know?'`);
  await send('Page.startScreencast', { format: 'jpeg', quality: 88, everyNthFrame: 1 });
  await sleep(1500);

  await check('find', 'examples/calls_bad.py');
  await screenshot('docs/find.png');
  await glide('.finding');
  await sleep(3000);

  await check('prove', 'python3 examples/calls_bad.py', 'python3 examples/calls_fixed.py');
  await screenshot('docs/prove.png');
  await sleep(2500);
  await send('Page.stopScreencast');

  // Frames come only when the page changes: each one lasts until the next,
  // but no longer than a second, so the waits are shortened.
  const list = shots.map((s, i) => `file '${s.file}'\nduration ${Math.min(1, ((shots[i + 1]?.at ?? s.at + 2) - s.at)).toFixed(3)}`);
  writeFileSync(join(home, 'list.txt'), `${list.join('\n')}\nfile '${shots.at(-1).file}'\n`);
  execFileSync('ffmpeg', ['-y', '-loglevel', 'error', '-f', 'concat', '-safe', '0', '-i', join(home, 'list.txt'),
    '-vf', 'fps=30,format=yuv420p', '-c:v', 'libx264', '-crf', '28', '-movflags', '+faststart', 'docs/demo.mp4']);
  console.log(`docs/demo.mp4 from ${shots.length} frames, docs/find.png, docs/prove.png`);
} finally {
  socket.close();
  browser.kill();
  server.kill();
  await sleep(200);
  rmSync(home, { recursive: true, force: true });
}
