import { describe, expect, it } from "vitest";
import source from "../../custom_components/wallview/pairing.py?raw";

const ORIGIN = "https://ha.example:8123";
const PANEL = "0123456789abcdef0123456789abcdef";
const TOKENS = { access_token: "a", token_type: "Bearer", refresh_token: "r", expires_in: 1800 };

const page = source.slice(source.indexOf('PAGE = """') + 10, source.indexOf('"""', source.indexOf('PAGE = """') + 10));
const script = page.slice(page.indexOf("<script>") + 8, page.indexOf("</script>"));

function open(hash: string): { next: string; stored: string | null } {
  const stored = new Map<string, string>();
  const replaced: string[] = [];
  const location = { origin: ORIGIN, pathname: "/api/wallview/pair", hash, replace: (url: string) => replaced.push(url) };
  const history = { replaceState: () => undefined };
  const localStorage = { setItem: (key: string, value: string) => stored.set(key, value) };
  new Function("location", "history", "localStorage", script)(location, history, localStorage);
  expect(replaced).toHaveLength(1);
  return { next: replaced[0], stored: stored.get("hassTokens") ?? null };
}

function fragment(next: string | null, tokens: unknown): string {
  const parameters = new URLSearchParams();
  if (tokens !== null) {
    parameters.set("tokens", typeof tokens === "string" ? tokens : JSON.stringify(tokens));
  }
  if (next !== null) {
    parameters.set("next", next);
  }
  return `#${parameters.toString()}`;
}

describe("pair page", () => {
  it.each([
    [null, `${ORIGIN}/`],
    ["/", `${ORIGIN}/`],
    ["/lovelace/0", `${ORIGIN}/lovelace/0`],
    [`${ORIGIN}/lovelace/0?kiosk`, `${ORIGIN}/lovelace/0`],
    ["/lovelace#section", `${ORIGIN}/lovelace`],
    [`/wallview?panel=${PANEL}`, `${ORIGIN}/wallview?panel=${PANEL}`],
    [`/wallview/home?panel=${PANEL}`, `${ORIGIN}/wallview/home?panel=${PANEL}`],
    [`/wallview?panel=${PANEL}&x=1`, `${ORIGIN}/wallview`],
    [`/wallview?panel=${PANEL.toUpperCase()}`, `${ORIGIN}/wallview`],
    [`/wallviewx?panel=${PANEL}`, `${ORIGIN}/wallviewx`],
    ["/apix", `${ORIGIN}/apix`],
    ["/api/wallview/pair", `${ORIGIN}/`],
    ["/auth/authorize", `${ORIGIN}/`],
    ["/auth", `${ORIGIN}/`],
    ["/%61pi/states", `${ORIGIN}/`],
    ["/%2e%2e/api", `${ORIGIN}/`],
    ["/./api/x", `${ORIGIN}/`],
    ["/%E0", `${ORIGIN}/`],
    ["//evil.example/x", `${ORIGIN}/`],
    ["/.//evil.example/x", `${ORIGIN}//evil.example/x`],
    ["/a/..//evil.example", `${ORIGIN}//evil.example`],
    ["\\\\evil.example/x", `${ORIGIN}/`],
    ["https://evil.example/", `${ORIGIN}/`],
    ["javascript:alert(1)", `${ORIGIN}/`],
  ])("continues from next %s to %s", (next, expected) => {
    expect(open(fragment(next, TOKENS)).next).toBe(expected);
  });

  it("stores valid tokens for the frontend", () => {
    const stored = JSON.parse(open(fragment("/", TOKENS)).stored ?? "null");
    expect(stored).toMatchObject({ ...TOKENS, hassUrl: ORIGIN, clientId: `${ORIGIN}/` });
  });

  it.each([
    ["missing", null],
    ["not JSON", "{"],
    ["empty", {}],
    ["no refresh token", { ...TOKENS, refresh_token: undefined }],
    ["expiry not a number", { ...TOKENS, expires_in: "1800" }],
    ["expiry not positive", { ...TOKENS, expires_in: 0 }],
  ])("stores nothing and still continues when tokens are %s", (_, tokens) => {
    expect(open(fragment("/lovelace", tokens))).toEqual({ next: `${ORIGIN}/lovelace`, stored: null });
  });
});
