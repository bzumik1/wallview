import { readdirSync, readFileSync, statSync } from "node:fs";

const DIR = new URL("../custom_components/wallview/frontend/", import.meta.url);
const EAGER_LIMIT = 80 * 1024;
const TOTAL_LIMIT = 160 * 1024;

const eager = new Set();
const visit = (file) => {
  if (eager.has(file)) return;
  eager.add(file);
  const source = readFileSync(new URL(file, DIR), "utf8");
  for (const match of source.matchAll(/(?:^|[;}\s])(?:import\s*(?:[^"'()]*?from\s*)?)["']\.\/([^"']+\.js)["']/g)) visit(match[1]);
};
visit("wallview.js");

const size = (file) => statSync(new URL(file, DIR)).size;
const all = readdirSync(DIR).filter((f) => f.endsWith(".js"));
const eagerBytes = [...eager].reduce((sum, f) => sum + size(f), 0);
const totalBytes = all.reduce((sum, f) => sum + size(f), 0);
console.log(JSON.stringify({ eager: [...eager], eagerBytes, totalBytes, lazy: all.filter((f) => !eager.has(f)) }));
if (eagerBytes > EAGER_LIMIT || totalBytes > TOTAL_LIMIT) {
  console.error(`over budget: eager ${eagerBytes} > ${EAGER_LIMIT} or total ${totalBytes} > ${TOTAL_LIMIT}`);
  process.exit(1);
}
