import { writeFileSync } from "node:fs";

const [port, seconds = "5", out = "", expression = ""] = process.argv.slice(2);
if (!port) {
  console.error("usage: node cdptrace.mjs <port> [seconds] [trace.json] [\"<async js function>\"]");
  process.exit(2);
}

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

const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const page = targets.find((t) => t.type === "page");
const ws = new WebSocket(page.webSocketDebuggerUrl);
let id = 0;
const pending = new Map();
const events = [];
let traceComplete = null;
const send = (method, params = {}) =>
  new Promise((resolve) => {
    const i = ++id;
    pending.set(i, resolve);
    ws.send(JSON.stringify({ id: i, method, params }));
  });
ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) {
    pending.get(m.id)(m);
    pending.delete(m.id);
  }
  if (m.method === "Tracing.dataCollected") events.push(...m.params.value);
  if (m.method === "Tracing.tracingComplete") traceComplete();
};

function summarize() {
  const threads = new Map();
  for (const e of events) {
    if (e.ph === "M" && e.name === "thread_name") threads.set(`${e.pid}:${e.tid}`, e.args.name);
  }
  const threadOf = (e) => threads.get(`${e.pid}:${e.tid}`) || "?";
  const complete = events.filter((e) => e.ph === "X" && typeof e.dur === "number");
  const groups = {};
  for (const [group, names] of Object.entries(WATCHED)) {
    const matching = complete.filter((e) => names.includes(e.name));
    const byThread = {};
    for (const e of matching) byThread[threadOf(e)] = (byThread[threadOf(e)] || 0) + e.dur / 1000;
    groups[group] = {
      count: matching.length,
      ms: +(matching.reduce((a, e) => a + e.dur, 0) / 1000).toFixed(1),
      threads: Object.fromEntries(Object.entries(byThread).map(([k, v]) => [k, +v.toFixed(1)])),
    };
  }
  const mainTasks = complete
    .filter((e) => threadOf(e) === "CrRendererMain" && (e.name === "RunTask" || e.name === "ThreadControllerImpl::RunTask"))
    .map((e) => e.dur / 1000)
    .sort((a, b) => a - b);
  const busy = mainTasks.reduce((a, b) => a + b, 0);
  const ends = (name, thread) => complete.filter((e) => e.name === name && (!thread || threadOf(e) === thread)).map((e) => e.ts + e.dur).sort((a, b) => a - b);
  const commits = ends("Commit", "CrRendererMain");
  const activations = ends("ActivateLayerTree");
  const frames = ends("DrawFrame");
  const draws = ends("Display::DrawAndSwap");
  const after = (list, t) => (t === undefined ? undefined : list.find((x) => x >= t));
  const ms = (t, from) => (t === undefined ? null : +((t - from) / 1000).toFixed(1));
  const marks = events
    .filter((e) => e.cat?.includes("blink.user_timing") && (e.ph === "R" || e.ph === "I" || e.ph === "n" || e.ph === "b") && !e.name.startsWith("navigation"))
    .sort((a, b) => a.ts - b.ts)
    .map((e) => {
      const commit = after(commits, e.ts);
      const activation = after(activations, commit);
      const frame = after(frames, activation);
      const draw = after(draws, frame);
      return { name: e.name, toCommitMs: ms(commit, e.ts), toActivateMs: ms(activation, e.ts), toDrawMs: ms(draw, e.ts) };
    });
  return {
    seconds: Number(seconds),
    events: events.length,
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
  };
}

ws.onopen = async () => {
  const started = await send("Tracing.start", {
    traceConfig: { includedCategories: CATEGORIES, recordMode: "recordAsMuchAsPossible" },
    transferMode: "ReportEvents",
  });
  if (started.error) {
    console.error(JSON.stringify(started.error));
    process.exit(1);
  }
  const waited = new Promise((r) => setTimeout(r, Number(seconds) * 1000));
  if (expression) {
    const r = await send("Runtime.evaluate", { expression: `(${expression})()`, awaitPromise: true, returnByValue: true });
    if (r.result?.exceptionDetails) console.error(JSON.stringify(r.result.exceptionDetails));
  }
  await waited;
  const done = new Promise((r) => (traceComplete = r));
  await send("Tracing.end");
  await done;
  if (out) writeFileSync(out, JSON.stringify({ traceEvents: events }));
  console.log(JSON.stringify(summarize()));
  process.exit(0);
};
