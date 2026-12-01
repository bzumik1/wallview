import { readFileSync } from "node:fs";
import { build } from "esbuild";

const manifest = JSON.parse(readFileSync(new URL("../custom_components/wallview/manifest.json", import.meta.url)));

await build({
  entryPoints: ["src/index.ts"],
  outfile: "../custom_components/wallview/frontend/wallview.js",
  bundle: true,
  format: "esm",
  target: "es2022",
  minify: true,
  legalComments: "eof",
  charset: "utf8",
  define: { __WALLVIEW_VERSION__: JSON.stringify(manifest.version) },
  logLevel: "info",
});
