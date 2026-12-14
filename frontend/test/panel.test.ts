import { afterEach, describe, expect, it } from "vitest";
import "../src/index";
import "../src/panel";
import { formatTime } from "../src/fmt";
import type { HomeAssistant } from "../src/hass";
import { fakeHass } from "./fake-hass";

type Panel = HTMLElement & { hass: HomeAssistant; panel: unknown; jump(i: number): void };

const home = () =>
  fakeHass({
    areas: [["living_room", "Living room"]],
    entities: [
      { id: "light.ceiling", area: "living_room", state: "on", attributes: { brightness: 128 } },
      { id: "light.lamp", area: "living_room", state: "off" },
    ],
  });

const settle = async () => {
  for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 20));
};

const mount = async (hass: HomeAssistant, config: Record<string, unknown> = {}): Promise<Panel> => {
  const panel = document.createElement("wallview-panel-impl") as Panel;
  panel.panel = { component_name: "custom", url_path: "wallview", config: { version: "test", ...config } };
  panel.hass = hass;
  document.body.append(panel);
  await settle();
  return panel;
};

const pages = (panel: Panel) => [...panel.shadowRoot!.querySelectorAll(".page")];

afterEach(() => {
  document.body.replaceChildren();
  history.replaceState(null, "", "/");
});

describe("wallview panel", () => {
  it("falls back to the strategy when the dashboard does not exist and signals ready", async () => {
    const hass = home();
    hass.connection.sendMessagePromise = async () => Promise.reject({ code: "config_not_found" });
    const panel = await mount(hass, { dashboard: "dashboard-missing" });
    expect(pages(panel)).toHaveLength(2);
    await new Promise((r) => setTimeout(r, 100));
    expect(location.hash).toBe("#wallview-ready");
  });

  it("shows a message and retries when the dashboard cannot be loaded", async () => {
    const hass = home();
    let calls = 0;
    hass.connection.sendMessagePromise = async () => {
      calls++;
      return Promise.reject({ code: "unknown_error" });
    };
    const panel = await mount(hass, { dashboard: "dashboard-broken" });
    expect(pages(panel)[0].classList.contains("message")).toBe(true);
    expect(calls).toBe(1);
  });

  it("renders only views it can show and normalises strategy options", async () => {
    const hass = home();
    hass.connection.sendMessagePromise = async () =>
      ({
        views: [
          { type: "custom:wallview-view", title: "A", cards: [{ type: "custom:wallview-tile", entity: "light.lamp" }] },
          { type: "sections", title: "B", sections: [] },
          { title: "C", subview: true, cards: [] },
          { title: "D", cards: [{ type: "tile", entity: "light.lamp" }] },
        ],
      }) as never;
    const panel = await mount(hass, { dashboard: "dashboard-own" });
    expect(pages(panel)).toHaveLength(2);
    expect(pages(panel)[1].querySelector("wallview-unsupported")).not.toBeNull();

    const other = home();
    other.connection.sendMessagePromise = async () => ({ strategy: { type: "custom:wallview", options: { hidden_areas: ["living_room"] } } }) as never;
    document.body.replaceChildren();
    const normalised = await mount(other, { dashboard: "dashboard-strategy" });
    expect(pages(normalised)).toHaveLength(1);
  });

  it("does not freeze when the browser cancels a touch that never scrolls", async () => {
    const hass = home();
    const panel = await mount(hass);
    panel.jump(1);
    await settle();
    panel.shadowRoot!.getElementById("pager")!.dispatchEvent(new Event("pointercancel"));
    await new Promise((r) => setTimeout(r, 300));
    const next = { ...hass, states: { ...hass.states, "light.lamp": { ...hass.states["light.lamp"], state: "on" } } };
    panel.hass = next;
    await settle();
    const lamp = [...pages(panel)[1].querySelectorAll("wallview-tile")].find((t) => (t as unknown as { config: { entity: string } }).config.entity === "light.lamp") as unknown as { hass: HomeAssistant };
    expect(lamp.hass).toBe(next);
  });

  it("uses Home Assistant's time zone only while it is on the page", async () => {
    const hass = home();
    hass.locale = { language: "en", time_format: "24", time_zone: "local" };
    hass.config = { time_zone: "Asia/Tokyo" };
    const noon = new Date("2026-12-13T12:00:00Z");
    const local = new Intl.DateTimeFormat("en", { hour: "numeric", minute: "2-digit", hour12: false }).format(noon);
    const panel = await mount(hass);
    expect(formatTime(hass, noon)).toBe("21:00");
    panel.remove();
    expect(formatTime(hass, noon)).toBe(local);
  });

  it("reloads at rest after a rebuild with the same version", async () => {
    const hass = home();
    const panel = await mount(hass, { build: "aaaa" });
    panel.panel = { component_name: "custom", url_path: "wallview", config: { version: "test", build: "bbbb" } };
    expect((panel as unknown as { wanted?: string }).wanted).toBe("reload");
  });

  it("keeps a requested reload across a detach", async () => {
    const hass = home();
    const panel = await mount(hass);
    panel.panel = { component_name: "custom", url_path: "wallview", config: { version: "newer" } };
    expect((panel as unknown as { wanted?: string }).wanted).toBe("reload");
    panel.remove();
    await settle();
    document.body.append(panel);
    await settle();
    expect((panel as unknown as { wanted?: string }).wanted).toBe("reload");
  });

  it("keeps delivering states after Home Assistant detaches and re-attaches it", async () => {
    const hass = home();
    const panel = await mount(hass);
    panel.jump(1);
    await settle();
    panel.remove();
    await settle();
    document.body.append(panel);
    await settle();
    const next = { ...hass, states: { ...hass.states, "light.lamp": { ...hass.states["light.lamp"], state: "on" } } };
    panel.hass = next;
    await settle();
    const lamp = [...pages(panel)[1].querySelectorAll("wallview-tile")].find((t) => (t as unknown as { config: { entity: string } }).config.entity === "light.lamp") as unknown as { hass: HomeAssistant };
    expect(lamp.hass).toBe(next);
  });
});
