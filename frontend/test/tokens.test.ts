import { describe, expect, it } from "vitest";
import { radius } from "../../docs/design/tokens.json";

const ONE_OFF_COLOURS: Record<string, string[]> = {
  "details/cover.ts": ["#1e3a5f", "#2563eb", "#cbd5e1"],
  "details/dimmer.ts": [
    "#dbeafe",
    "#fdba74",
    "#fef3c7",
    "#fff",
    "hsl(0 90% 58%)",
    "hsl(120 90% 50%)",
    "hsl(180 90% 50%)",
    "hsl(240 90% 62%)",
    "hsl(300 90% 60%)",
    "hsl(360 90% 58%)",
    "hsl(60 90% 55%)",
    "rgba(255,255,255,.1)",
    "rgba(255,255,255,.25)",
    "rgba(255,255,255,.6)",
  ],
  "details/media.ts": ["#312e81", "#7c3aed", "#fff"],
};

const ONE_OFF_RADII: Record<string, number[]> = {
  "details/media.ts": [3],
  "lazy.ts": [12],
  "view.ts": [8, 8],
};

const files = Object.entries(import.meta.glob("../src/**/*.ts", { query: "?raw", import: "default", eager: true })).map(
  ([path, text]): [string, string] => [path.replace("../src/", ""), text],
);

const colourLiterals = (text: string): string[] =>
  [...new Set([...text.matchAll(/#[0-9a-fA-F]{3,8}(?![0-9a-zA-Z_-])|(?:rgb|hsl)a?\(\s*\d[^)]*\)/g)].map((match) => match[0].toLowerCase().replace(/\s+/g, " ")))].sort();

const ruleAround = (text: string, index: number): string => text.slice(text.lastIndexOf("{", index), text.indexOf("}", index));

const offTokenRadii = (text: string): number[] => {
  const tokens = new Set(Object.values(radius.dashboard));
  return [...text.matchAll(/border-radius:\s*([0-9.]+)px/g)].flatMap((match) => {
    const value = Number(match[1]);
    const sizes = [...ruleAround(text, match.index).matchAll(/(?<![\w-])(?:height|width):\s*([0-9.]+)px/g)].map((size) => Number(size[1]));
    return tokens.has(value) || sizes.includes(2 * value) ? [] : [value];
  });
};

describe("the dashboard takes its colours and radii from tokens.json", () => {
  it("writes no colour literal outside the listed one-offs", () => {
    const found = Object.fromEntries(files.map(([path, text]) => [path, colourLiterals(text)]).filter(([, literals]) => literals.length));
    expect(found).toEqual(ONE_OFF_COLOURS);
  });

  it("uses a dashboard radius, half the element's size, or a listed one-off", () => {
    const found = Object.fromEntries(files.map(([path, text]) => [path, offTokenRadii(text)]).filter(([, radii]) => radii.length));
    expect(found).toEqual(ONE_OFF_RADII);
  });
});
