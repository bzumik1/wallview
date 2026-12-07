import { describe, expect, it } from "vitest";
import { color, radius } from "../../docs/design/tokens.json";

const ONE_OFF_COLOURS: Record<string, string[]> = {
  "details/colour.ts": ["hsl(${h} 70% 80%)", "hsl(${h} 90% ${l}%)"],
  "details/cover.ts": ["#1e3a5f", "#2563eb", "#cbd5e1"],
  "details/dimmer.ts": [
    "#dbeafe",
    "#fdba74",
    "#fef3c7",
    "#fff",
    "#fff",
    "hsl(0 90% 58%)",
    "hsl(120 90% 50%)",
    "hsl(180 90% 50%)",
    "hsl(240 90% 62%)",
    "hsl(300 90% 60%)",
    "hsl(360 90% 58%)",
    "hsl(60 90% 55%)",
    "hsl(var(--h) 70% 80%)",
    "hsl(var(--h) 90% var(--l))",
    "hsla(${tint}, ${on ? 0.22 : 0})",
    "hsla(${tint}, 0)",
    "rgba(255,255,255,.1)",
    "rgba(255,255,255,.25)",
    "rgba(255,255,255,.6)",
  ],
  "details/media.ts": ["#312e81", "#7c3aed", "#fff"],
  "tokens.ts": ["rgba(${rgb},${alpha})"],
};

const ONE_OFF_RADII: Record<string, string[]> = {
  "details/media.ts": ["3px"],
  "lazy.ts": ["12px"],
  "view.ts": ["8px", "8px"],
};

const NAMED_COLOURS =
  "aliceblue antiquewhite aqua aquamarine azure beige bisque black blanchedalmond blue blueviolet brown burlywood cadetblue chartreuse chocolate coral cornflowerblue cornsilk crimson cyan darkblue darkcyan darkgoldenrod darkgray darkgreen darkgrey darkkhaki darkmagenta darkolivegreen darkorange darkorchid darkred darksalmon darkseagreen darkslateblue darkslategray darkslategrey darkturquoise darkviolet deeppink deepskyblue dimgray dimgrey dodgerblue firebrick floralwhite forestgreen fuchsia gainsboro ghostwhite gold goldenrod gray green greenyellow grey honeydew hotpink indianred indigo ivory khaki lavender lavenderblush lawngreen lemonchiffon lightblue lightcoral lightcyan lightgoldenrodyellow lightgray lightgreen lightgrey lightpink lightsalmon lightseagreen lightskyblue lightslategray lightslategrey lightsteelblue lightyellow lime limegreen linen magenta maroon mediumaquamarine mediumblue mediumorchid mediumpurple mediumseagreen mediumslateblue mediumspringgreen mediumturquoise mediumvioletred midnightblue mintcream mistyrose moccasin navajowhite navy oldlace olive olivedrab orange orangered orchid palegoldenrod palegreen paleturquoise palevioletred papayawhip peachpuff peru pink plum powderblue purple rebeccapurple red rosybrown royalblue saddlebrown salmon sandybrown seagreen seashell sienna silver skyblue slateblue slategray slategrey snow springgreen steelblue tan teal thistle tomato turquoise violet wheat white whitesmoke yellow yellowgreen".split(" ");

const COLOUR_PROPERTY =
  /(?<![\w-])(?:--[\w-]+|color|filter|mask|-webkit-mask|-webkit-text-fill-color|-webkit-text-stroke(?:-color)?|background(?:-color|-image)?|border(?:-[a-z]+)*|outline(?:-color)?|fill|stroke|stop-color|flood-color|lighting-color|box-shadow|text-shadow|caret-color|accent-color|text-decoration(?:-color)?|column-rule(?:-color)?|scrollbar-color|-webkit-tap-highlight-color)\s*[:=]\s*["']?((?:\$\{[^}]*\}|url\((?:"[^"]*"|'[^']*'|[^)"'`])*\)|[^;{}"'`])*)/gi;
const STYLE_WRITE = /\.style\.[a-z]\w*\s*=(?!=)\s*((?:(?!\s\/\/)[^;\n])*)|\.setProperty\(\s*(?:"[^"]*"|'[^']*'|`[^`]*`|[^,;\n]+?)\s*,\s*((?:(?!\s\/\/)[^;\n])*)/gi;
const NAMED_COLOUR = new RegExp(`(?<![\\w$.#-])(?:${NAMED_COLOURS.join("|")})(?![\\w-])`, "gi");
const HEX_COLOUR = /#[0-9a-f]{3,8}(?![\w-])/gi;
const COLOUR_FUNCTION = /(?<![\w$.-])(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch|color|color-mix|light-dark)\((?!var\(--wv-[a-z0-9-]+-rgb\))/gi;

const RADIUS = /(?<![\w-])(?:-webkit-)?border-(?:(?:top|bottom|start|end)-(?:left|right|start|end)-)?radius\s*:\s*((?:\$\{[^}]*\}|[^;{}"'`])*)/gi;
const LENGTH = /(-?\d*\.?\d+)([a-z%]*)/gi;
const SIZE = /(?<![\w-])(width|height)\s*:\s*([0-9.]+)px/g;

const files = Object.entries(import.meta.glob("../src/**/*.ts", { query: "?raw", import: "default", eager: true })).map(
  ([path, text]): [string, string] => [path.replace("../src/", ""), text],
);

const balanced = (text: string, open: number): string => {
  let depth = 0;
  for (let index = open; index < text.length; index++) {
    if (text[index] === "(") depth++;
    if (text[index] === ")" && --depth === 0) return text.slice(0, index + 1);
  }
  return text;
};

const colourLiterals = (text: string): string[] => {
  const hexes = [...text.matchAll(HEX_COLOUR)].map((match) => match[0]);
  const functions = [...text.matchAll(COLOUR_FUNCTION)].map((match) => {
    const call = text.slice(match.index);
    return balanced(call, call.indexOf("("));
  });
  const writes = [...text.matchAll(STYLE_WRITE)];
  const insideWrite = (index: number) => writes.some((write) => index > write.index && index < write.index + write[0].length);
  const values = [
    ...[...text.matchAll(COLOUR_PROPERTY)].filter((match) => !insideWrite(match.index)).map((match) => match[1]),
    ...writes.map((write) => write[1] ?? write[2]),
  ];
  const named = values.flatMap((value) => [...value.matchAll(NAMED_COLOUR)].map((word) => word[0]));
  return [...hexes, ...functions, ...named].map((literal) => literal.toLowerCase().replace(/\s+/g, " ")).sort();
};

const DEFINED = new Set([
  ...Object.keys(color),
  ...Object.entries(color).flatMap(([name, value]) => (/^#[0-9a-f]{6}$/i.test(value) ? [`${name}-rgb`] : [])),
]);

const undefinedProperties = (text: string): string[] => {
  const defined = new Set([...DEFINED, ...[...text.matchAll(/--wv-([\w-]+)\s*:/g)].map((match) => match[1])]);
  return [...text.matchAll(/var\(\s*--wv-([\w$-]+)/g)].map((match) => match[1]).filter((name) => !defined.has(name));
};

const ruleAround = (text: string, index: number): string => {
  const start = Math.max(...["{", "}", '"', "'", "`"].map((mark) => text.lastIndexOf(mark, index)));
  const ends = ["{", "}", '"', "'", "`"].map((mark) => text.indexOf(mark, index)).filter((end) => end >= 0);
  return text.slice(start + 1, ends.length ? Math.min(...ends) : text.length);
};

const halfTheShorterSide = (rule: string, value: number): boolean => {
  const sizes = [...rule.matchAll(SIZE)].map((size) => Number(size[2]));
  return sizes.length > 0 && 2 * value === Math.min(...sizes);
};

const offTokenRadii = (text: string): string[] => {
  const tokens = new Set(Object.values(radius.dashboard));
  return [...text.matchAll(RADIUS)].flatMap((match) => {
    const value = match[1].trim();
    if (value.includes("${")) return [value];
    const rule = ruleAround(text, match.index);
    return [...value.replace(/--[\w-]+/g, "").matchAll(LENGTH)].flatMap(([length, number, unit]) => {
      const size = Number(number);
      if (size === 0 || length === "50%") return [];
      if (unit === "px" && (tokens.has(size) || halfTheShorterSide(rule, size))) return [];
      return [length];
    });
  });
};

describe("the dashboard takes its colours and radii from tokens.json", () => {
  it("writes no colour literal outside the listed one-offs", () => {
    const found = Object.fromEntries(files.map(([path, text]) => [path, colourLiterals(text)]).filter(([, literals]) => literals.length));
    expect(found).toEqual(ONE_OFF_COLOURS);
  });

  it("uses a dashboard radius, half the element's shorter side, or a listed one-off", () => {
    const found = Object.fromEntries(files.map(([path, text]) => [path, offTokenRadii(text)]).filter(([, radii]) => radii.length));
    expect(found).toEqual(ONE_OFF_RADII);
  });

  it("refers only to custom properties that tokens.json or the dashboard defines", () => {
    const all = files.map(([, text]) => text).join("\n");
    expect(undefinedProperties(all)).toEqual([]);
  });

  it("finds the literals a looser check would miss", () => {
    expect(colourLiterals("el.style.backgroundColor = \"red\"; el.style.setProperty(\"--x\", \"navy\")")).toEqual(["navy", "red"]);
    expect(colourLiterals("el.style.color = \"red\"; el.style.setProperty(name.trim(), \"teal\"); el.style.setProperty(`--a`, String(a) + \" tan\")")).toEqual(["red", "tan", "teal"]);
    expect(colourLiterals("el.style.fill = on ? \"red\" : \"\"\nel.style.WebkitTextFillColor = \"navy\"\nthis.style.cssText = \"color:white;display:block\"")).toEqual(["navy", "red", "white"]);
    expect(colourLiterals("el.style.setProperty(\"--x\", v) // red light")).toEqual([]);
    expect(colourLiterals("el.style.background = \"url(//cdn.example/x.svg) red\"\nel.style.backgroundImage = \"url(https://x/a.svg), linear-gradient(tan, navy)\"")).toEqual(["navy", "red", "tan"]);
    expect(colourLiterals("if (el.style.display === \"red\") x()")).toEqual([]);
    expect(colourLiterals("a{background:url(\"x.svg\") no-repeat white}")).toEqual(["white"]);
    expect(colourLiterals("a{opacity:1} b{} `color-mix(in srgb, var(--wv-text) 50%, black)` light-dark(var(--wv-text), var(--wv-surface))")).toEqual([
      "color-mix(in srgb, var(--wv-text) 50%, black)",
      "light-dark(var(--wv-text), var(--wv-surface))",
    ]);
    expect(colourLiterals("el.style.display = \"block\"; el.style.zIndex = String(i)")).toEqual([]);
    expect(undefinedProperties("a{color:var(--wv-text);background:rgba(var(--wv-primary-rgb),.2);border:var(--wv-own)} :host{--wv-own:1px}")).toEqual([]);
    expect(undefinedProperties("a{color:var(--wv-txet);background:rgba(var(--wv-card-rgb),.2)}")).toEqual(["txet", "card-rgb"]);
    expect(undefinedProperties("a{color:var(--wv-Text);fill:var(--wv-text_2);stroke:var(--wv-${n})}")).toEqual(["Text", "text_2", "$"]);
    expect(colourLiterals("a{color:white;background:RGB(1, 2, 3)}")).toEqual(["rgb(1, 2, 3)", "white"]);
    expect(colourLiterals("a{background:oklch(70% .1 200);border-color:hwb(0 0% 0%);fill:color(srgb 1 0 0)}")).toEqual(["color(srgb 1 0 0)", "hwb(0 0% 0%)", "oklch(70% .1 200)"]);
    expect(colourLiterals("<circle fill=\"red\"></circle>")).toEqual(["red"]);
    expect(colourLiterals("`rgb(${r},${g},${b})`")).toEqual(["rgb(${r},${g},${b})"]);
    expect(colourLiterals("a{background:rgba(var(--wv-primary-rgb),.28);color:rgba(var(--wv-text-2-rgb),.5)} .blue{white-space:nowrap}")).toEqual([]);
    expect(colourLiterals("a{filter:drop-shadow(0 0 2px black);-webkit-text-fill-color:white}")).toEqual(["black", "white"]);
    expect(offTokenRadii("a{width:36px;height:36px;border-radius:18px 7px}")).toEqual(["7px"]);
    expect(offTokenRadii("a{-webkit-border-radius:7px}")).toEqual(["7px"]);
    expect(offTokenRadii("a{border-top-left-radius:7px;border-bottom-right-radius:var(--r,9px)}")).toEqual(["7px", "9px"]);
    expect(offTokenRadii("a{border-radius:1em}b{border-radius:${r}px}")).toEqual(["1em", "${r}px"]);
    expect(offTokenRadii("a{width:200px;height:10px;border-radius:100px}c{height:30px;border-radius:15px}")).toEqual(["100px"]);
    expect(offTokenRadii("a{width:10px} <i style=\"height:24px;border-radius:12px\"></i>")).toEqual([]);
    expect(offTokenRadii("a{width:10px} <i style=\"width:6px;border-radius:12px\"></i>")).toEqual(["12px"]);
  });
});
