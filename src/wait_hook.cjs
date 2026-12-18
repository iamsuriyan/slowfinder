// Loaded into Node before the program. Records how long each `await` and each
// callback in the program's own code had to wait, and for what.
'use strict';
const { createHook } = require('node:async_hooks');
const fs = require('node:fs');
const net = require('node:net');
const http = require('node:http');
const https = require('node:https');
const childProcess = require('node:child_process');
const { syncBuiltinESMExports } = require('node:module');
const { threadId } = require('node:worker_threads');

const out = process.env.SLOWFINDER_WAITS;
const MAX = 300000;
const MIN_WAIT = 0.3; // milliseconds
const write = fs.writeFileSync;
const now = () => performance.timeOrigin + performance.now();
// Only this thread if possible: Node compiles code in other threads.
const usage = (process.threadCpuUsage ?? process.cpuUsage).bind(process);
const cpu = () => { const u = usage(); return (u.user + u.system) / 1000; };
const rows = [];
const live = new Map(); // async id -> wait that has not ended
const own = new Set(); // promises returned by the program's async functions, or by Promise.all
const ops = new Map(); // async id -> thing Node is doing in the background
let finished = []; // the latest of those that ended
let count = 0;

const KINDS = {
  FSREQCALLBACK: 'disk', FSREQPROMISE: 'disk', PROCESSWRAP: 'process', Timeout: 'sleep',
  GETADDRINFOREQWRAP: 'network', TCPCONNECTWRAP: 'network', PIPECONNECTWRAP: 'network', HTTPCLIENTREQUEST: 'network',
};

function stack(limit) {
  const { stackTraceLimit, prepareStackTrace } = Error;
  Error.stackTraceLimit = limit;
  Error.prepareStackTrace = (_, sites) => sites;
  const o = {};
  Error.captureStackTrace(o, init);
  const sites = o.stack;
  Error.stackTraceLimit = stackTraceLimit;
  Error.prepareStackTrace = prepareStackTrace;
  const list = Array.isArray(sites) ? sites : [];
  // Node's own hook code is on top.
  let i = 0;
  while (i < list.length && /async_hooks/.test(list[i].getFileName() ?? '')) i++;
  return list.slice(i);
}
// When the program is itself an installed package, such as npm, that package
// is the program's own code.
let main = process.argv[1] ?? '';
try { main = fs.realpathSync(main); } catch { /* not a file */ }
const home = /^.*\/node_modules\/(?:@[^/]+\/)?[^/]+\//.exec(main)?.[0];
const isOwn = (site) => {
  let file = site?.getFileName();
  if (!file || file === __filename) return false;
  if (file.startsWith('file://')) file = file.slice(7);
  if (file[0] !== '/') return false;
  return !(home && file.startsWith(home) ? file.slice(home.length - 1) : file).includes('/node_modules/');
};
const places = (sites) => sites.filter(isOwn).slice(0, 4).map((s) => [
  decodeURI(s.getFileName().replace('file://', '')), s.getLineNumber(), s.getFunctionName() ?? 'top level of the script',
]);

function init(id, type, trigger) {
  if (count >= MAX) return;
  if (type === 'PROMISE') {
    count++;
    const sites = stack(10);
    const top = sites[0];
    if (!top) return;
    const name = top.getFunctionName();
    if (isOwn(top)) {
      // Either an `await`, or the result of calling an async function. Only an
      // `await` is ever continued, so the other kind is never reported.
      if (!own.has(trigger)) live.set(id, { start: now(), cpu: cpu(), before: snapshot(), places: places(sites), source: 'await' });
      own.add(id);
    } else if (isOwn(sites[1]) && /^(all|allSettled|race|any)$/.test(name)) {
      own.add(id);
    } else if (isOwn(sites[1]) && name === 'then' && !own.has(trigger)) {
      live.set(id, { start: now(), cpu: cpu(), before: snapshot(), places: places(sites), source: 'await' });
    }
    return;
  }
  const kind = KINDS[type];
  if (!kind) return;
  count++;
  const sites = stack(25);
  const first = sites.findIndex(isOwn);
  // Libraries set timers as a safety net. Only count the program's own.
  if (kind === 'sleep' && !(first >= 0 && sites.slice(0, first).every((s) => /timers/.test(s.getFileName() ?? '')))) return;
  ops.set(id, { kind, detail: '', start: now() });
  begin(kind);
  if (first >= 0) live.set(id, { start: now(), cpu: cpu(), places: places(sites), source: 'callback', kind });
}

// For each kind: how many are going on, since when, for how long in total, and
// for the network how many answers came.
const totals = { network: [0, 0, 0, 0], disk: [0, 0, 0, 0], process: [0, 0, 0, 0], sleep: [0, 0, 0, 0], stream: [0, 0, 0, 0] };
function begin(kind) {
  const t = totals[kind];
  if (t[0]++ === 0) t[1] = now();
}
function end(kind) {
  const t = totals[kind];
  if (--t[0] === 0) t[2] += now() - t[1];
}
const snapshot = () => Object.entries(totals).map(([kind, t]) => [kind, t[2] + (t[0] ? now() - t[1] : 0), t[3]]);

function endOp(id) {
  const op = ops.get(id);
  if (!op) return;
  ops.delete(id);
  end(op.kind);
  op.end = now();
  finished.push(op);
  if (finished.length > 400) finished = finished.slice(200);
}

function before(id) {
  endOp(id);
  const wait = live.get(id);
  if (!wait) return;
  live.delete(id);
  const ended = now();
  // Time spent computing in between is not waiting.
  const waited = Math.max(0, ended - wait.start - Math.max(0, cpu() - wait.cpu));
  if (waited < MIN_WAIT || rows.length >= MAX) return;
  let best = null, score = 0.5;
  if (!wait.kind) {
    for (const op of finished) {
      const overlap = Math.min(op.end, ended) - Math.max(op.start, wait.start);
      const s = overlap / (Math.max(op.end, ended) - Math.min(op.start, wait.start));
      if (s > score) { best = op; score = s; }
    }
    // Not one thing, but many behind a single `await`.
    if (!best) {
      let most = 0.5 * (ended - wait.start);
      snapshot().forEach(([kind, time, n], i) => {
        if (time - wait.before[i][1] < most) return;
        most = time - wait.before[i][1];
        best = { kind, detail: n - wait.before[i][2] > 1 ? `${n - wait.before[i][2]} parts` : '' };
      });
    }
  }
  rows.push([wait.start, wait.start + waited, wait.source, wait.kind ?? best?.kind ?? 'other', best?.detail ?? '', ...wait.places.flat()]);
}

// From sending a request to getting an answer, for every kind of client. This
// only watches: adding a listener could make the program miss data.
const asked = Symbol('slowfinder');
const latest = Symbol('slowfinder');
const { _writeGeneric, push, _destroy } = net.Socket.prototype;
const peer = (s) => (s?.remoteAddress ? `${s.remoteAddress}:${s.remotePort}` : '');
function answered(socket) {
  const a = socket[asked];
  if (!a) return;
  socket[asked] = undefined;
  end('network');
  totals.network[3]++; // a question and its answer
  finished.push({ kind: 'network', detail: peer(socket), start: a.start, end: now() });
  addCallback(a.start, a.cpu, 'network', peer(socket), a.places);
}
net.Socket.prototype._writeGeneric = function (...args) {
  if (!this.server && !this[asked]) {
    this[asked] = { start: now(), cpu: cpu(), places: places(stackHere()) };
    begin('network');
  }
  return _writeGeneric.apply(this, args);
};
net.Socket.prototype.push = function (chunk, ...rest) {
  if (chunk && !this.server) {
    if (this[asked]) answered(this);
    else if (this[latest]) finished.push({ kind: 'stream', detail: peer(this), start: this[latest], end: now() });
    this[latest] = now();
  }
  return push.call(this, chunk, ...rest);
};
net.Socket.prototype._destroy = function (...args) {
  if (this[asked]) end('network');
  this[asked] = undefined;
  return _destroy.apply(this, args);
};

function addCallback(start, used, kind, detail, found) {
  const waited = now() - start - (cpu() - used);
  if (found.length && waited >= MIN_WAIT && rows.length < MAX) rows.push([start, start + waited, 'callback', kind, detail, ...found.flat()]);
}

// Node sends a request a moment later, when the caller is no longer known.
for (const module of [http, https]) {
  for (const name of ['request', 'get']) {
    const original = module[name];
    module[name] = function (...args) {
      const start = now(), used = cpu(), found = places(stackHere());
      const request = original.apply(this, args);
      const { emit } = request;
      request.emit = function (event, ...rest) {
        if (event === 'response') {
          addCallback(start, used, 'network', peer(request.socket), found);
        }
        return emit.call(this, event, ...rest);
      };
      return request;
    };
  }
}

// Calls that block the whole program.
function time(module, name, kind) {
  const original = module[name];
  module[name] = function (...args) {
    const start = now(), used = cpu();
    try {
      return original.apply(this, args);
    } finally {
      const end = now(), waited = Math.max(0, end - start - (cpu() - used));
      if (waited >= MIN_WAIT && rows.length < MAX) {
        const found = places(stackHere());
        if (found.length) rows.push([start, start + waited, 'await', kind, '', ...found.flat()]);
      }
    }
  };
}
function stackHere() {
  const { stackTraceLimit, prepareStackTrace } = Error;
  Error.stackTraceLimit = 30;
  Error.prepareStackTrace = (_, sites) => sites;
  const sites = new Error().stack;
  Error.stackTraceLimit = stackTraceLimit;
  Error.prepareStackTrace = prepareStackTrace;
  return Array.isArray(sites) ? sites : [];
}
for (const name of ['execSync', 'execFileSync', 'spawnSync']) time(childProcess, name, 'process');
for (const name of ['fsyncSync', 'fdatasyncSync']) time(fs, name, 'save');
for (const name of ['readFileSync', 'writeFileSync', 'appendFileSync', 'readSync', 'writeSync', 'copyFileSync']) time(fs, name, 'disk');
time(Atomics, 'wait', 'threads');
syncBuiltinESMExports();

const hook = createHook({ init, before, destroy: endOp }).enable();
let saved = false;
function save() {
  if (saved) return;
  saved = true;
  hook.disable();
  const { idle } = performance.eventLoopUtilization();
  if (threadId === 0) rows.push([0, idle, 'main', 'idle', '']);
  const text = rows.map((r) => r.map((c) => String(c).replace(/[\t\n]/g, ' ')).join('\t') + '\n').join('');
  if (out) write(`${out}.${process.pid}.${threadId}`, text);
}
process.on('exit', save);
// Ctrl+C: Node stops without its 'exit' event. If the program has no handler
// of its own, save and then stop the way Node would have.
for (const name of ['SIGINT', 'SIGTERM']) {
  const stop = () => {
    if (process.listenerCount(name) > 1) return;
    save();
    process.removeListener(name, stop);
    process.kill(process.pid, name);
  };
  if (threadId === 0) process.on(name, stop);
}
