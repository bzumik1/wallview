import { readdirSync, readFileSync, rmSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { build } from "esbuild";

const manifest = JSON.parse(readFileSync(new URL("../custom_components/wallview/manifest.json", import.meta.url)));

const TAG = /\b(html|css|svg)`/g;

const squeeze = (text, kind) => {
  if (!kind || !text.includes("\n")) return text;
  if (kind === "css") return text.replace(/\s*\n\s*/g, " ").replace(/\s*([{};,])\s*/g, "$1");
  return text.replace(/>\s*\n\s*</g, "><").replace(/\s*\n\s*/g, " ");
};

const skipString = (src, i) => {
  const quote = src[i];
  for (let j = i + 1; j < src.length; j++) {
    if (src[j] === "\\") j++;
    else if (src[j] === quote) return j + 1;
  }
  throw new Error("unterminated string");
};

const expression = (src, i) => {
  let out = "";
  let depth = 0;
  while (i < src.length) {
    const c = src[i];
    if (c === "'" || c === '"') {
      const j = skipString(src, i);
      out += src.slice(i, j);
      i = j;
      continue;
    }
    if (c === "`") {
      const tagged = /\b(html|css|svg)$/.exec(out);
      const [text, j] = template(src, i + 1, tagged ? tagged[1] : null);
      out += "`" + text;
      i = j;
      continue;
    }
    if (c === "{") depth++;
    if (c === "}") {
      if (depth === 0) return [out + "}", i + 1];
      depth--;
    }
    out += c;
    i++;
  }
  throw new Error("unterminated expression");
};

const template = (src, i, kind) => {
  let out = "";
  let segment = "";
  while (i < src.length) {
    const c = src[i];
    if (c === "\\") {
      segment += c + src[i + 1];
      i += 2;
      continue;
    }
    if (c === "`") return [out + squeeze(segment, kind) + "`", i + 1];
    if (c === "$" && src[i + 1] === "{") {
      out += squeeze(segment, kind) + "${";
      segment = "";
      const [expr, j] = expression(src, i + 2);
      out += expr;
      i = j;
      continue;
    }
    segment += c;
    i++;
  }
  throw new Error("unterminated template");
};

export const minifyTemplates = (src) => {
  let out = "";
  let i = 0;
  for (;;) {
    TAG.lastIndex = i;
    const match = TAG.exec(src);
    if (!match) return out + src.slice(i);
    const start = match.index + match[0].length;
    out += src.slice(i, start);
    const [text, end] = template(src, start, match[1]);
    out += text;
    i = end;
  }
};

const templates = {
  name: "minify-templates",
  setup(context) {
    context.onLoad({ filter: /[\\/]src[\\/].*\.ts$/ }, async (args) => ({ contents: minifyTemplates(await readFile(args.path, "utf8")), loader: "ts" }));
  },
};

const OUT = new URL("../custom_components/wallview/frontend/", import.meta.url);

if (process.argv[1] === new URL(import.meta.url).pathname) {
  for (const file of readdirSync(OUT)) if (file.endsWith(".js")) rmSync(new URL(file, OUT));
  await build({
    entryPoints: { wallview: "src/index.ts" },
    outdir: OUT.pathname,
    splitting: true,
    chunkNames: "wallview-[name]-[hash]",
    bundle: true,
    format: "esm",
    target: "es2022",
    minify: true,
    legalComments: "eof",
    charset: "utf8",
    plugins: [templates],
    define: { __WALLVIEW_VERSION__: JSON.stringify(manifest.version) },
    logLevel: "info",
  });
}
