const [port, seconds = "0"] = process.argv.slice(2);
if (!port) {
  console.error("usage: node cdplayers.mjs <port> [seconds]");
  process.exit(2);
}

const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const page = targets.find((t) => t.type === "page");
const ws = new WebSocket(page.webSocketDebuggerUrl);
let id = 0;
const pending = new Map();
let latest = null;
let changed = null;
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
  if (m.method === "LayerTree.layerTreeDidChange" && m.params.layers) {
    latest = m.params.layers;
    if (changed) changed();
  }
};

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function snapshot() {
  await send("Runtime.evaluate", { expression: "new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))", awaitPromise: true });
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
  await send("LayerTree.enable");
  const before = await snapshot();
  const layers = [];
  for (const l of before) layers.push(await describe(l));
  const reasons = {};
  for (const l of layers) for (const r of l.reasons) reasons[r] = (reasons[r] || 0) + 1;
  const viewport = 480 * 480;
  const result = {
    layers: layers.length,
    drawing: layers.filter((l) => l.drawsContent).length,
    areaScreens: +(layers.filter((l) => l.drawsContent).reduce((a, l) => a + l.width * l.height, 0) / viewport).toFixed(2),
    reasons,
    list: layers,
  };
  if (Number(seconds) > 0) {
    const counts = new Map(before.map((l) => [l.layerId, l.paintCount]));
    await sleep(Number(seconds) * 1000);
    const after = await snapshot();
    result.repaintedDuring = after
      .filter((l) => l.paintCount > (counts.get(l.layerId) ?? 0))
      .map((l) => ({ id: l.layerId, width: Math.round(l.width), height: Math.round(l.height), paints: l.paintCount - (counts.get(l.layerId) ?? 0) }));
  }
  console.log(JSON.stringify(result));
  process.exit(0);
};
