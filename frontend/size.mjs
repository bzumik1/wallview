import { readdirSync, readFileSync, statSync } from "node:fs";

const DIR = new URL("../custom_components/wallview/frontend/", import.meta.url);
const EAGER_LIMIT = 80 * 1024;
const TOTAL_LIMIT = 166 * 1024;

const eager = new Set();
const visit = (file, files) => {
  if (files.has(file)) return;
  files.add(file);
  const source = readFileSync(new URL(file, DIR), "utf8");
  for (const match of source.matchAll(/(?:^|[;}\s])(?:import\s*(?:[^"'()]*?from\s*)?)["']\.\/([^"']+\.js)["']/g)) visit(match[1], files);
};
visit("wallview.js", eager);

const size = (file) => statSync(new URL(file, DIR)).size;
const all = readdirSync(DIR).filter((f) => f.endsWith(".js"));
const eagerBytes = [...eager].reduce((sum, f) => sum + size(f), 0);
const totalBytes = all.reduce((sum, f) => sum + size(f), 0);
const cssBytes = readdirSync(DIR).filter(f => f.endsWith(".css")).reduce((sum, f) => sum + size(f), 0);
const firstUseBytes = eagerBytes + cssBytes;
const panel = new Set(eager);
for (const file of all) if (file.startsWith("wallview-panel-")) visit(file, panel);
const panelBytes = cssBytes + [...panel].reduce((sum, f) => sum + size(f), 0);
console.log(JSON.stringify({ eager: [...eager], eagerBytes, totalBytes, cssBytes, firstUseBytes, panelBytes, combinedBytes: totalBytes + cssBytes, lazy: all.filter((f) => !eager.has(f)) }));
if (eagerBytes > EAGER_LIMIT || totalBytes > TOTAL_LIMIT) {
  console.error(`over budget: eager ${eagerBytes} > ${EAGER_LIMIT} or total ${totalBytes} > ${TOTAL_LIMIT}`);
  process.exit(1);
}
