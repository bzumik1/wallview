const [port, seconds = "0"] = process.argv.slice(2);
if (!port) {
  console.error("usage: node cdplayers.mjs <port> [seconds]");
  process.exit(2);
}

const fail = (message) => {
  console.error(message);
  process.exit(1);
};
setTimeout(() => fail(`no result within ${Number(seconds) + 60} s`), Number(seconds) * 1000 + 60000);

const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const page = targets.find((t) => t.type === "page");
const ws = new WebSocket(page.webSocketDebuggerUrl);
let id = 0;
const pending = new Map();
let latest = null;
let changed = null;
let counting = null;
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
  if (m.method === "LayerTree.layerPainted" && counting) counting.set(m.params.layerId, (counting.get(m.params.layerId) || 0) + 1);
  if (m.method === "LayerTree.layerTreeDidChange" && m.params.layers) {
    latest = m.params.layers;
    if (changed) changed();
  }
};

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function snapshot() {
  const r = await send("Runtime.evaluate", { expression: "new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))", awaitPromise: true, timeout: 5000 });
  if (r.error) console.error(JSON.stringify(r.error));
  if (!latest) await Promise.race([new Promise((r) => (changed = r)), sleep(2000)]);
  return latest ? latest.map((l) => ({ ...l })) : [];
}

async function describe(layer) {
  const r = await send("LayerTree.compositingReasons", { layerId: layer.layerId });
  return {
    id: layer.layerId,
    parent: layer.parentLayerId || null,
    node: layer.backendNodeId || null,
    x: Math.round(layer.offsetX),
    y: Math.round(layer.offsetY),
    width: Math.round(layer.width),
    height: Math.round(layer.height),
    drawsContent: layer.drawsContent,
    paintCount: layer.paintCount,
    scrollRects: (layer.scrollRects || []).map((s) => s.type),
    reasons: r.result?.compositingReasonIds || r.result?.compositingReasons || [],
  };
}

ws.onopen = async () => {
  const enabled = await send("LayerTree.enable");
  if (enabled.error) fail(JSON.stringify(enabled.error));
  const before = await snapshot();
  const layers = [];
  for (const l of before) layers.push(await describe(l));
  const reasons = {};
  for (const l of layers) for (const r of l.reasons) reasons[r] = (reasons[r] || 0) + 1;
  const root = layers.find((l) => l.reasons.includes("Viewport") || l.reasons.includes("RootScroller"));
  const viewport = root ? root.width * root.height : 480 * 480;
  const result = {
    layers: layers.length,
    drawing: layers.filter((l) => l.drawsContent).length,
    areaScreens: +(layers.filter((l) => l.drawsContent).reduce((a, l) => a + l.width * l.height, 0) / viewport).toFixed(2),
    reasons,
    list: layers,
  };
  if (Number(seconds) > 0) {
    const counts = new Map(before.map((l) => [l.layerId, l.paintCount]));
    counting = new Map();
    await sleep(Number(seconds) * 1000);
    const painted = counting;
    counting = null;
    const after = await snapshot();
    const ids = new Set([...painted.keys(), ...after.filter((l) => l.paintCount > (counts.get(l.layerId) ?? 0)).map((l) => l.layerId)]);
    result.repaintedDuring = [...ids].map((layerId) => {
      const l = after.find((x) => x.layerId === layerId) || before.find((x) => x.layerId === layerId) || {};
      return {
        id: layerId,
        width: Math.round(l.width || 0),
        height: Math.round(l.height || 0),
        paintEvents: painted.get(layerId) || 0,
        paintCountDelta: l.paintCount !== undefined ? l.paintCount - (counts.get(layerId) ?? 0) : null,
      };
    });
  }
  console.log(JSON.stringify(result));
  process.exit(0);
};
