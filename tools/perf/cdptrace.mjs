import { writeFileSync } from "node:fs";

const [port, seconds = "5", out = "", expression = ""] = process.argv.slice(2);
if (!port) {
  console.error("usage: node cdptrace.mjs <port> [seconds] [trace.json] [\"<async js function>\"]");
  process.exit(2);
}

const events = [];
let tracing = false;
const fail = (message) => {
  console.error(message);
  if (tracing && out) {
    writeFileSync(out, JSON.stringify({ traceEvents: events }));
    console.error(`partial trace (${events.length} events) written to ${out}`);
  }
  process.exit(1);
};
const overall = setTimeout(() => fail(`no result within ${Number(seconds) + 60} s`), Number(seconds) * 1000 + 60000);
let flushTimer = null;
const armFlush = () => {
  clearTimeout(flushTimer);
  flushTimer = setTimeout(() => fail("Tracing.tracingComplete: no trace data for 30 s"), 30000);
};

const CATEGORIES = [
  "devtools.timeline",
  "disabled-by-default-devtools.timeline",
  "disabled-by-default-devtools.timeline.frame",
  "blink.user_timing",
  "cc",
  "viz",
  "input",
  "benchmark",
  "v8",
  "toplevel",
];
const WATCHED = {
  raster: ["RasterTask"],
  paint: ["Paint", "PaintImage"],
  layout: ["Layout"],
  style: ["UpdateLayoutTree", "RecalculateStyles"],
  layerize: ["Layerize", "UpdateLayer", "CompositeLayers"],
  commit: ["Commit", "ProxyMain::BeginMainFrame::commit"],
  script: ["FunctionCall", "EvaluateScript", "v8.callFunction", "TimerFire", "FireAnimationFrame", "EventDispatch"],
  gc: ["MinorGC", "MajorGC", "V8.GC_SCAVENGER", "V8.GC_MARK_COMPACTOR", "BlinkGC.AtomicPhase"],
  draw: ["Display::DrawAndSwap"],
};
const TASKS = ["RunTask", "ThreadControllerImpl::RunTask"];
const TIMING_MARKS = new Set([
  "navigationStart",
  "unloadEventStart",
  "unloadEventEnd",
  "redirectStart",
  "redirectEnd",
  "fetchStart",
  "domainLookupStart",
  "domainLookupEnd",
  "connectStart",
  "connectEnd",
  "secureConnectionStart",
  "requestStart",
  "responseStart",
  "responseEnd",
  "domLoading",
  "domInteractive",
  "domContentLoadedEventStart",
  "domContentLoadedEventEnd",
  "domComplete",
  "loadEventStart",
  "loadEventEnd",
  "commitNavigationEnd",
  "first-paint",
  "first-contentful-paint",
  "largest-contentful-paint",
]);

const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const page = targets.find((t) => t.type === "page");
const ws = new WebSocket(page.webSocketDebuggerUrl);
let id = 0;
const pending = new Map();
let traceComplete = null;
let dataLossOccurred = null;
const send = (method, params = {}, ms = 30000) =>
  new Promise((resolve) => {
    const i = ++id;
    const timer = setTimeout(() => fail(`${method}: no reply within ${ms / 1000} s`), ms);
    pending.set(i, (m) => {
      clearTimeout(timer);
      resolve(m);
    });
    ws.send(JSON.stringify({ id: i, method, params }));
  });
ws.onerror = (e) => fail(e.message || "devtools connection error");
ws.onclose = () => fail("devtools connection closed");
ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) {
    pending.get(m.id)(m);
    pending.delete(m.id);
  }
  if (m.method === "Tracing.dataCollected") {
    events.push(...m.params.value);
    if (flushTimer) armFlush();
  }
  if (m.method === "Tracing.tracingComplete") {
    dataLossOccurred = m.params?.dataLossOccurred ?? null;
    traceComplete?.();
  }
};

const isUserTiming = (e) => e.cat?.includes("blink.user_timing") && ["R", "I", "n", "b"].includes(e.ph);
const isMark = (e) => isUserTiming(e) && e.ph !== "b" && !TIMING_MARKS.has(e.name);

function busyByThread(list, from = -Infinity, to = Infinity) {
  const intervals = new Map();
  for (const e of list) {
    const start = Math.max(e.ts, from);
    const end = Math.min(e.ts + e.dur, to);
    if (end <= start) continue;
    const key = `${e.pid}:${e.tid}`;
    if (!intervals.has(key)) intervals.set(key, []);
    intervals.get(key).push([start, end]);
  }
  const busy = new Map();
  for (const [key, spans] of intervals) {
    spans.sort((a, b) => a[0] - b[0]);
    let sum = 0;
    let reached = -Infinity;
    for (const [start, end] of spans) {
      if (end <= reached) continue;
      sum += end - Math.max(start, reached);
      reached = end;
    }
    busy.set(key, sum / 1000);
  }
  return busy;
}

const total = (busy) => [...busy.values()].reduce((a, b) => a + b, 0);

function summarize() {
  const threads = new Map();
  for (const e of events) {
    if (e.ph === "M" && e.name === "thread_name") threads.set(`${e.pid}:${e.tid}`, e.args.name);
  }
  const threadOf = (e) => threads.get(`${e.pid}:${e.tid}`) || "?";
  const pageFrames = events.find((e) => e.name === "TracingStartedInBrowser")?.args?.data?.frames || [];
  const rendererPid = pageFrames.find((f) => !f.parent && f.processId)?.processId ?? events.find(isMark)?.pid ?? null;
  if (rendererPid === null) console.error("renderer pid not found, the summary covers every process");
  const inRenderer = (e) => rendererPid === null || e.pid === rendererPid;
  const complete = events.filter((e) => e.ph === "X" && typeof e.dur === "number");
  const groups = {};
  for (const [group, names] of Object.entries(WATCHED)) {
    const matching = complete.filter((e) => names.includes(e.name) && (group === "draw" || inRenderer(e)));
    const perThread = busyByThread(matching);
    const byThread = {};
    for (const [key, ms] of perThread) {
      const name = threads.get(key) || "?";
      byThread[name] = (byThread[name] || 0) + ms;
    }
    groups[group] = {
      count: matching.length,
      ms: +total(perThread).toFixed(1),
      threads: Object.fromEntries(Object.entries(byThread).map(([k, v]) => [k, +v.toFixed(1)])),
    };
  }
  const mainTaskEvents = complete.filter((e) => inRenderer(e) && threadOf(e) === "CrRendererMain" && TASKS.includes(e.name));
  const mainTasks = mainTaskEvents.map((e) => e.dur / 1000).sort((a, b) => a - b);
  const busy = mainTasks.reduce((a, b) => a + b, 0);
  const ends = (name, filter = inRenderer) => complete.filter((e) => e.name === name && filter(e)).map((e) => e.ts + e.dur).sort((a, b) => a - b);
  const commits = ends("Commit", (e) => inRenderer(e) && threadOf(e) === "CrRendererMain");
  const activations = ends("ActivateLayerTree");
  const frames = ends("DrawFrame");
  const draws = ends("Display::DrawAndSwap", () => true);
  const rasters = complete.filter((e) => e.name === "RasterTask" && inRenderer(e));
  const traceEnd = events.reduce((a, e) => (typeof e.ts === "number" ? Math.max(a, e.ts + (e.dur || 0)) : a), 0);
  const after = (list, t) => (t === undefined ? undefined : list.find((x) => x >= t));
  const ms = (t, from) => (t === undefined ? null : +((t - from) / 1000).toFixed(1));
  const markEvents = events.filter((e) => isMark(e) && inRenderer(e)).sort((a, b) => a.ts - b.ts);
  const marks = markEvents.map((e, i) => {
    const commit = after(commits, e.ts);
    const activation = after(activations, commit);
    const frame = after(frames, activation);
    const draw = after(draws, frame);
    const until = markEvents[i + 1]?.ts ?? traceEnd;
    return {
      name: e.name,
      toCommitMs: ms(commit, e.ts),
      toActivateMs: ms(activation, e.ts),
      toDrawMs: ms(draw, e.ts),
      windowMs: ms(until, e.ts),
      rasterTasks: rasters.filter((r) => r.ts >= e.ts && r.ts < until).length,
      mainBusyMs: +total(busyByThread(mainTaskEvents, e.ts, until)).toFixed(1),
    };
  });
  const ignoredMarks = events
    .filter((e) => isUserTiming(e) && !isMark(e) && inRenderer(e))
    .sort((a, b) => a.ts - b.ts)
    .map((e) => e.name);
  return {
    seconds: Number(seconds),
    events: events.length,
    rendererPid,
    dataLossOccurred,
    mainThread: {
      tasks: mainTasks.length,
      busyMs: +busy.toFixed(1),
      p95TaskMs: mainTasks.length ? +mainTasks[Math.min(mainTasks.length - 1, Math.floor(mainTasks.length * 0.95))].toFixed(2) : null,
      longestTaskMs: mainTasks.length ? +mainTasks[mainTasks.length - 1].toFixed(1) : null,
      over16ms: mainTasks.filter((d) => d > 16.7).length,
      over50ms: mainTasks.filter((d) => d > 50).length,
    },
    ...groups,
    marks,
    ignoredMarks,
  };
}

ws.onopen = async () => {
  const started = await send("Tracing.start", {
    traceConfig: { includedCategories: CATEGORIES, recordMode: "recordAsMuchAsPossible" },
    transferMode: "ReportEvents",
  });
  if (started.error) fail(JSON.stringify(started.error));
  tracing = true;
  const waited = new Promise((r) => setTimeout(r, Number(seconds) * 1000));
  if (expression) {
    const limit = Number(seconds) * 1000 + 30000;
    const r = await send("Runtime.evaluate", { expression: `(${expression})()`, awaitPromise: true, returnByValue: true, timeout: limit }, limit);
    if (r.error) console.error(JSON.stringify(r.error));
    if (r.result?.exceptionDetails) console.error(JSON.stringify(r.result.exceptionDetails));
  }
  await waited;
  const done = new Promise((r) => (traceComplete = r));
  clearTimeout(overall);
  armFlush();
  const ended = await send("Tracing.end");
  if (ended.error) fail(JSON.stringify(ended.error));
  await done;
  clearTimeout(flushTimer);
  if (out) writeFileSync(out, JSON.stringify({ traceEvents: events }));
  console.log(JSON.stringify(summarize()));
  process.exit(0);
};
