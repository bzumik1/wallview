import { afterEach, describe, expect, it, vi } from "vitest";
import "../src/details/index";
import { effectName, hasWhiteMode, hueDistance, nearestField, read, supportsColour } from "../src/details/colour";
import { Expect } from "../src/details/shared";
import type { HassEntity, HomeAssistant } from "../src/hass";
import { fakeHass } from "./fake-hass";

const settle = async (rounds = 5) => {
  for (let i = 0; i < rounds; i++) await new Promise((r) => setTimeout(r, 20));
};

type Calls = { service: string; data: Record<string, unknown> }[];
type Dimmer = HTMLElement & { onPress(action: string): void; hass: HomeAssistant; overlay: boolean; setActive(on: boolean): void; setConfig(c: unknown): void; shadowRoot: ShadowRoot };

const light = (state: string, attributes: Record<string, unknown>, extra: Partial<HassEntity> = {}): HassEntity => ({
  entity_id: "light.strip",
  state,
  attributes: { supported_color_modes: ["hs", "color_temp"], ...attributes },
  last_changed: "",
  last_updated: "t0",
  ...extra,
});

const setup = async (s: HassEntity, others: Record<string, HassEntity> = {}) => {
  const hass = fakeHass({ areas: [["living_room", "Living room"]], entities: [] });
  hass.states = { "light.strip": s, ...others };
  const calls: Calls = [];
  let ctx = 0;
  hass.callService = async (_domain, service, data) => {
    calls.push({ service, data: data ?? {} });
    return { context: { id: `ctx-${++ctx}` } };
  };
  const element = document.createElement("wallview-dimmer-impl") as Dimmer;
  element.overlay = true;
  element.setConfig({ entity: "light.strip" });
  element.hass = hass;
  document.body.append(element);
  element.setActive(true);
  await settle();
  const report = async (state: HassEntity) => {
    element.hass = { ...element.hass, states: { ...element.hass.states, "light.strip": state } };
    await settle();
  };
  return { element, calls, report, hass, lastContext: () => `ctx-${ctx}` };
};

const marked = (element: Dimmer) => [...element.shadowRoot.querySelectorAll(".f")].findIndex((f) => f.classList.contains("on"));
const pending = (element: Dimmer) => !!element.shadowRoot.querySelector(".f.on.wait");

afterEach(() => {
  document.body.replaceChildren();
  vi.useRealTimers();
});

describe("colour helpers", () => {
  it("measures hue around the circle and finds the nearest field", () => {
    expect(hueDistance(359, 1)).toBe(2);
    expect(hueDistance(10, 350)).toBe(20);
    expect(nearestField(359.3)).toBe(0);
    expect(nearestField(241.2)).toBe(9);
    expect(nearestField(230)).toBe(8);
  });

  it("reads colour only in colour modes, and effects case-insensitively", () => {
    expect(read(light("on", { color_mode: "color_temp", hs_color: [28, 65] })).showsColour).toBe(false);
    expect(read(light("on", { color_mode: "xy", hs_color: [280, 90] })).showsColour).toBe(true);
    expect(read(light("on", { color_mode: "hs", hs_color: [280, 15] })).showsColour).toBe(false);
    expect(effectName(light("on", { effect: "None" }))).toBeUndefined();
    expect(effectName(light("on", { effect: "Solid" }))).toBeUndefined();
    expect(effectName(light("on", { effect: "Rainbow" }))).toBe("Rainbow");
    expect(read(light("on", { color_mode: "hs", hs_color: [280, 90], effect: "Rainbow" })).showsColour).toBe(false);
  });

  it("asks every group member for colour and white mode", () => {
    const hass = fakeHass({ areas: [], entities: [] });
    hass.states = {
      "light.a": light("on", { supported_color_modes: ["hs", "white"] }, { entity_id: "light.a" }),
      "light.b": light("on", { supported_color_modes: ["color_temp"] }, { entity_id: "light.b" }),
      "light.c": light("on", { supported_color_modes: ["xy"] }, { entity_id: "light.c" }),
    };
    const group = (ids: string[]) => light("on", { supported_color_modes: ["hs", "color_temp", "white"], entity_id: ids }, { entity_id: "light.group" });
    expect(supportsColour(hass, group(["light.a", "light.b"]))).toBe(false);
    expect(supportsColour(hass, group(["light.a", "light.c"]))).toBe(true);
    expect(hasWhiteMode(hass, group(["light.a", "light.c"]))).toBe(false);
    expect(hasWhiteMode(hass, hass.states["light.a"])).toBe(true);
  });

  it("lets an unchanged state count as done when the time runs out", () => {
    vi.useFakeTimers();
    const updates: number[] = [];
    const expectation = new Expect(() => updates.push(1));
    expectation.set("colour", () => false, 5000, () => true);
    vi.advanceTimersByTime(5000);
    expect(expectation.has("colour")).toBe(false);
    expect(expectation.failed).toBe(false);
  });
});

describe("colour choice in the dimmer", () => {
  it("shows the Colour button only for colour lights and opens the choice at the dimmer", async () => {
    const plain = await setup(light("on", { supported_color_modes: ["color_temp"], color_mode: "color_temp", color_temp_kelvin: 2700 }));
    expect(plain.element.shadowRoot.querySelector(".cbtn")).toBeNull();
    document.body.replaceChildren();
    const { element } = await setup(light("on", { color_mode: "color_temp", color_temp_kelvin: 2700, hs_color: [28, 65] }));
    expect(element.shadowRoot.querySelector(".cbtn")).not.toBeNull();
    expect(element.shadowRoot.querySelector(".cbtn.on")).toBeNull();
    expect(element.shadowRoot.querySelector(".presets .chip.on")?.textContent).toContain("Warm");
    element.onPress("colour");
    await settle();
    expect(element.shadowRoot.querySelector(".sw")).not.toBeNull();
    expect(marked(element)).toBe(-1);
    element.setActive(false);
    await settle();
    expect(element.shadowRoot.querySelector(".sw")).toBeNull();
  });

  it("sends the tapped field with the chosen saturation and confirms by the call's context", async () => {
    const { element, calls, report, lastContext } = await setup(light("on", { color_mode: "hs", hs_color: [190, 90] }));
    element.onPress("colour");
    element.onPress("pastel");
    await settle();
    expect(calls.at(-1)).toEqual({ service: "turn_on", data: { hs_color: [190, 50] } });
    calls.length = 0;
    element.onPress("vivid");
    await settle();
    element.onPress("field:8");
    await settle();
    expect(calls.at(-1)).toEqual({ service: "turn_on", data: { hs_color: [225, 100] } });
    expect(marked(element)).toBe(8);
    expect(pending(element)).toBe(true);
    await new Promise((r) => setTimeout(r, 300));
    await report(light("on", { color_mode: "xy", hs_color: [241.2, 77] }, { last_updated: "t1", context: { id: lastContext() } }));
    expect(pending(element)).toBe(false);
    expect(marked(element)).toBe(8);
    await report(light("on", { color_mode: "xy", hs_color: [244, 78] }, { last_updated: "t2", context: { id: "other" } }));
    expect(marked(element)).toBe(8);
    await report(light("on", { color_mode: "xy", hs_color: [30, 78] }, { last_updated: "t3", context: { id: "other" } }));
    expect(marked(element)).toBe(nearestField(30));
  });

  it("shows one current choice while a command is pending", async () => {
    const { element } = await setup(light("on", { color_mode: "hs", hs_color: [280, 90], color_temp_kelvin: undefined }));
    expect(element.shadowRoot.querySelector(".cbtn.on")).not.toBeNull();
    element.onPress("kelvin:6500");
    await settle();
    expect(element.shadowRoot.querySelector(".cbtn.on")).toBeNull();
    expect(element.shadowRoot.querySelector(".presets .chip.pending")).not.toBeNull();
    element.onPress("colour");
    element.onPress("field:8");
    element.onPress("colour-back");
    await settle();
    expect(element.shadowRoot.querySelector(".cbtn.on.pending span")!.getAttribute("style")).toContain("hsl(225");
    expect(element.shadowRoot.querySelector(".presets .chip.on")).toBeNull();
  });

  it("shows a preset pending when it undoes a colour still on its way", async () => {
    const { element } = await setup(light("on", { color_mode: "color_temp", color_temp_kelvin: 2700, hs_color: [28, 65] }));
    element.onPress("colour");
    element.onPress("field:8");
    element.onPress("colour-back");
    element.onPress("kelvin:2700");
    await settle();
    expect(element.shadowRoot.querySelector(".presets .chip.pending")).not.toBeNull();
    expect(element.shadowRoot.querySelector(".cbtn.on")).toBeNull();
  });

  it("counts Warm as done when a failed colour left the light at Warm", async () => {
    const { element, hass } = await setup(light("on", { color_mode: "color_temp", color_temp_kelvin: 2700, hs_color: [28, 65] }));
    vi.useFakeTimers();
    hass.callService = async () => Promise.reject(new Error("failed"));
    element.onPress("colour");
    element.onPress("field:8");
    element.onPress("colour-back");
    hass.callService = async () => ({ context: { id: "warm" } });
    element.onPress("kelvin:2700");
    await vi.advanceTimersByTimeAsync(5100);
    vi.useRealTimers();
    await settle();
    expect(element.shadowRoot.querySelector(".st.warn")).toBeNull();
  });

  it("drops a kept pastel mark when the light turns white through hs", async () => {
    const { element, report, lastContext } = await setup(light("on", { color_mode: "hs", hs_color: [190, 90] }));
    element.onPress("colour");
    element.onPress("pastel");
    await new Promise((r) => setTimeout(r, 300));
    element.onPress("field:0");
    await new Promise((r) => setTimeout(r, 300));
    await report(light("on", { color_mode: "hs", hs_color: [0, 49.8] }, { last_updated: "t1", context: { id: lastContext() } }));
    expect(marked(element)).toBe(0);
    await report(light("on", { color_mode: "hs", hs_color: [0, 0] }, { last_updated: "t2", context: { id: "scene" } }));
    expect(marked(element)).toBe(-1);
  });

  it("re-sends the marked field's hue, never the reported one, when switching saturation", async () => {
    const { element, calls } = await setup(light("on", { color_mode: "xy", hs_color: [241.2, 77] }));
    element.onPress("colour");
    await settle();
    expect(marked(element)).toBe(9);
    element.onPress("pastel");
    await settle();
    expect(calls.at(-1)?.data).toEqual({ hs_color: [255, 50] });
  });

  it("counts an unchanged clipped colour as done after 5 s and keeps the tapped field", async () => {
    const { element, report } = await setup(light("on", { color_mode: "xy", hs_color: [241.2, 77] }));
    element.onPress("colour");
    await settle();
    vi.useFakeTimers();
    element.onPress("field:8");
    await vi.advanceTimersByTimeAsync(5100);
    vi.useRealTimers();
    await report({ ...element.hass.states["light.strip"] });
    expect(element.shadowRoot.querySelector(".st.warn")).toBeNull();
    expect(marked(element)).toBe(8);
  });

  it("turns an off light on with the colour and marks nothing while an effect runs", async () => {
    const { element, calls, report } = await setup(light("off", {}));
    element.onPress("colour");
    element.onPress("field:0");
    await settle();
    expect(calls.at(-1)?.data).toEqual({ hs_color: [0, 100] });
    expect(element.shadowRoot.querySelector(".power.pending.on")).not.toBeNull();
    await report(light("on", { color_mode: "hs", hs_color: [0, 100], effect: "Rainbow" }, { last_updated: "t1", context: { id: "ctx-9" } }));
    element.onPress("colour-back");
    await settle();
    expect(element.shadowRoot.querySelector(".st")!.textContent).toBe("Effect: Rainbow");
  });

  it("uses the white mode when the light has one, with a moderate level while off", async () => {
    const hasWhite = await setup(light("off", { supported_color_modes: ["hs", "white"] }));
    hasWhite.element.onPress("white");
    await settle();
    expect(hasWhite.calls.at(-1)?.data).toEqual({ white: true, brightness_pct: 50 });
    document.body.replaceChildren();
    const rgb = await setup(light("on", { supported_color_modes: ["rgbw"], color_mode: "rgbw", hs_color: [30, 80] }));
    expect(rgb.element.shadowRoot.querySelector(".presets.one")).not.toBeNull();
    rgb.element.onPress("white");
    await settle();
    expect(rgb.calls.at(-1)?.data).toEqual({ hs_color: [0, 0] });
    expect(rgb.element.shadowRoot.querySelector(".presets .chip.pending")).not.toBeNull();
    await rgb.report(light("on", { supported_color_modes: ["rgbw"], color_mode: "rgbw", hs_color: [0, 0.4] }, { last_updated: "t1" }));
    expect(rgb.element.shadowRoot.querySelector(".presets .chip.on:not(.pending)")).not.toBeNull();
  });
});
