import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../src/index";
import "../src/details/index";
import type { HomeAssistant } from "../src/hass";
import { generateDashboard } from "../src/strategy";
import { fakeHass } from "./fake-hass";

type Card = HTMLElement & { hass: HomeAssistant; setConfig(config: unknown): void; onTap(target: unknown): void; updateComplete: Promise<boolean> };
type Call = { domain: string; service: string; data: unknown; target: unknown };

const entities = [
  { id: "light.lamp", area: "study", state: "on" },
  { id: "light.desk", area: "study", state: "off" },
  { id: "cover.blinds", area: "study", state: "open", attributes: { device_class: "blind", supported_features: 15 } },
  { id: "cover.shutter", area: "study", state: "open", attributes: { device_class: "shutter", supported_features: 15 } },
  { id: "cover.garage", area: "study", state: "open", attributes: { device_class: "garage", supported_features: 15 } },
  { id: "cover.gate", area: "study", state: "closed", attributes: { device_class: "gate", supported_features: 15 } },
  { id: "cover.left", area: "study", state: "opening", attributes: { device_class: "blind", supported_features: 15 } },
  { id: "cover.right", area: "study", state: "closed", attributes: { device_class: "blind", supported_features: 15 } },
  { id: "scene.movie", area: "study", state: "2026-12-02T00:00:00Z" },
  { id: "scene.evening", state: "2026-12-02T00:00:00Z" },
  { id: "media_player.tv", state: "playing", attributes: { supported_features: 16385 } },
  { id: "script.night", area: "study", state: "off" },
  { id: "humidifier.room", area: "study", state: "off" },
  { id: "humidifier.bath", area: "study", state: "on" },
  { id: "lock.front", state: "locked" },
  { id: "alarm_control_panel.house", state: "disarmed" },
  { id: "switch.pump", area: "study", state: "on" },
  { id: "switch.heater", area: "study", state: "off" },
];

const make = (): { hass: HomeAssistant; calls: Call[] } => {
  const hass = fakeHass({ areas: [["study", "Study"]], entities });
  const calls: Call[] = [];
  hass.callService = (async (domain: string, service: string, data: unknown, target: unknown) => {
    calls.push({ domain, service, data, target });
  }) as HomeAssistant["callService"];
  return { hass, calls };
};

const mount = async (tag: string, config: Record<string, unknown>, hass: HomeAssistant): Promise<Card> => {
  const element = document.createElement(tag) as Card;
  element.setConfig({ type: `custom:${tag}`, ...config });
  element.hass = hass;
  document.body.append(element);
  await element.updateComplete;
  return element;
};

const pointer = (type: string, init: PointerEventInit = {}) => new PointerEvent(type, { pointerId: 1, isPrimary: true, bubbles: true, composed: true, clientX: 20, clientY: 20, ...init });

const tileOf = (card: Card) => card.shadowRoot!.querySelector(".tile") as HTMLElement;

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  document.body.replaceChildren();
});

describe("ordinary tile presses", () => {
  it.each([false, true])("keeps a reverse tap when HA confirms the displayed light state (render first: %s)", async (renderFirst) => {
    const { hass, calls } = make();
    const entity = "light.lamp";
    const card = await mount("wallview-tile", { entity }, hass);
    const node = tileOf(card);
    node.dispatchEvent(pointer("pointerdown"));
    node.dispatchEvent(pointer("pointerup"));
    await card.updateComplete;
    node.dispatchEvent(pointer("pointerdown"));
    card.hass = { ...hass, states: { ...hass.states, [entity]: { ...hass.states[entity], state: "off" } } };
    if (renderFirst) await card.updateComplete;
    node.dispatchEvent(pointer("pointerup"));
    expect(calls.map(({ service }) => service)).toEqual(["turn_off", "turn_on"]);
  });

  const cases = [
    ["scene.movie", "scene.evening", "", "turn_on"],
    ["script.night", "scene.movie", "", "turn_on"],
    ["light.lamp", "light.desk", "", "turn_off"],
    ["cover.blinds", "cover.shutter", "open", "open_cover"],
    ["media_player.tv", "light.lamp", "", "media_pause"],
  ] as const;

  it.each(cases)("keeps a stable %s press across unrelated updates", async (entity, _, button, service) => {
    const { hass, calls } = make();
    const card = await mount("wallview-tile", { entity }, hass);
    const node = button ? tileOf(card).querySelector("button")! : tileOf(card);
    node.dispatchEvent(pointer("pointerdown"));
    card.hass = { ...hass, states: { ...hass.states } };
    await card.updateComplete;
    node.dispatchEvent(pointer("pointerup"));
    expect(calls).toEqual([expect.objectContaining({ service, target: { entity_id: entity } })]);
  });

  it("rejects a stale down even if the original config returns before release", async () => {
    const { hass, calls } = make();
    const config = { type: "custom:wallview-tile", entity: "scene.movie" };
    const card = await mount("wallview-tile", config, hass);
    card.setConfig({ ...config, entity: "scene.evening" });
    tileOf(card).dispatchEvent(pointer("pointerdown"));
    card.setConfig(config);
    await card.updateComplete;
    tileOf(card).dispatchEvent(pointer("pointerup"));
    expect(calls).toEqual([]);
  });

  it("opens details once for a stable long press", async () => {
    const { hass, calls } = make();
    const card = await mount("wallview-tile", { entity: "media_player.tv" }, hass);
    const opened = vi.fn();
    card.addEventListener("wallview-details", opened);
    tileOf(card).dispatchEvent(pointer("pointerdown"));
    card.hass = { ...hass };
    await card.updateComplete;
    vi.advanceTimersByTime(650);
    tileOf(card).dispatchEvent(pointer("pointerup"));
    expect(opened).toHaveBeenCalledTimes(1);
    expect(calls).toEqual([]);
  });

  for (const timing of ["before down", "before render", "after render"]) {
    it.each(cases)("blocks retargeting %s " + timing, async (entity, next, button) => {
      const { hass, calls } = make();
      const card = await mount("wallview-tile", { entity }, hass);
      const node = button ? tileOf(card).querySelector("button")! : tileOf(card);
      const change = () => card.setConfig({ type: "custom:wallview-tile", entity: next });
      if (timing === "before down") change();
      node.dispatchEvent(pointer("pointerdown"));
      vi.advanceTimersByTime(50);
      if (timing !== "before down") change();
      if (timing !== "before render") await card.updateComplete;
      vi.advanceTimersByTime(10);
      node.dispatchEvent(pointer("pointerup"));
      expect(calls).toEqual([]);
    });
  }

  for (const render of [false, true]) {
    it.each([
      ["light.lamp", "off", {}],
      ["cover.blinds", "opening", {}],
      ["cover.blinds", "open", { device_class: "garage" }],
      ["media_player.tv", "paused", {}],
      ["media_player.tv", "playing", { supported_features: 4096 }],
    ] as const)("blocks a changed %s action with render=" + render, async (entity, state, attrs) => {
      const { hass, calls } = make();
      const card = await mount("wallview-tile", { entity }, hass);
      const node = tileOf(card).querySelector("button") ?? tileOf(card);
      node.dispatchEvent(pointer("pointerdown"));
      const old = hass.states[entity];
      card.hass = { ...hass, states: { ...hass.states, [entity]: { ...old, state, attributes: { ...old.attributes, ...attrs } } } };
      if (render) await card.updateComplete;
      node.dispatchEvent(pointer("pointerup"));
      expect(calls).toEqual([]);
    });

    it("blocks retargeted long presses with render=" + render, async () => {
      const { hass } = make();
      const card = await mount("wallview-tile", { entity: "cover.blinds" }, hass);
      const opened = vi.fn();
      card.addEventListener("wallview-details", opened);
      tileOf(card).dispatchEvent(pointer("pointerdown"));
      card.setConfig({ type: "custom:wallview-tile", entity: "cover.shutter" });
      if (render) await card.updateComplete;
      vi.advanceTimersByTime(650);
      expect(opened).not.toHaveBeenCalled();
    });
  }
});

describe("the strategy marks every card of a held target", () => {
  const cards = (hold_scenes: string[]) => {
    const { hass } = make();
    const dashboard = generateDashboard({ hold_scenes }, hass);
    return dashboard.views.flatMap((view) => view.cards);
  };

  it("sets hold on the room tile of a held scene or script and on no other", () => {
    const all = cards(["scene.movie", "script.night", "scene.evening"]);
    const held = all.filter((card) => card.hold).map((card) => card.entity);
    expect(held.sort()).toEqual(["scene.movie", "script.night"]);
    expect(all.find((card) => card.entity === "light.lamp")?.hold).toBeUndefined();
  });

  it("sets nothing when no scene needs a hold", () => {
    expect(cards([]).filter((card) => card.hold)).toEqual([]);
  });
});

describe("a held scene in a room tile", () => {
  it("does not run on a tap and shows the hint", async () => {
    const { hass, calls } = make();
    const tile = await mount("wallview-tile", { entity: "scene.movie", hold: true }, hass);
    const node = tileOf(tile);
    node.dispatchEvent(pointer("pointerdown"));
    vi.advanceTimersByTime(100);
    node.dispatchEvent(pointer("pointerup"));
    vi.advanceTimersByTime(100);
    await tile.updateComplete;
    expect(calls).toEqual([]);
    expect(tile.shadowRoot!.textContent).toContain("Hold");
  });

  it("runs after the full hold", async () => {
    const { hass, calls } = make();
    const tile = await mount("wallview-tile", { entity: "script.night", hold: true }, hass);
    tileOf(tile).dispatchEvent(pointer("pointerdown"));
    vi.advanceTimersByTime(900);
    expect(calls).toEqual([]);
    vi.advanceTimersByTime(200);
    expect(calls).toEqual([{ domain: "script", service: "turn_on", data: {}, target: { entity_id: "script.night" } }]);
    tileOf(tile).dispatchEvent(pointer("pointerup"));
    vi.advanceTimersByTime(100);
    expect(calls.length).toBe(1);
  });

  it("does not run when the tile is removed during the hold", async () => {
    const { hass, calls } = make();
    const tile = await mount("wallview-tile", { entity: "scene.movie", hold: true }, hass);
    tileOf(tile).dispatchEvent(pointer("pointerdown"));
    vi.advanceTimersByTime(500);
    tile.remove();
    vi.advanceTimersByTime(2000);
    expect(calls).toEqual([]);
  });

  it("still runs on one tap when no hold is set", async () => {
    const { hass, calls } = make();
    const tile = await mount("wallview-tile", { entity: "scene.movie" }, hass);
    const node = tileOf(tile);
    node.dispatchEvent(pointer("pointerdown"));
    vi.advanceTimersByTime(50);
    node.dispatchEvent(pointer("pointerup"));
    vi.advanceTimersByTime(100);
    expect(calls).toEqual([{ domain: "scene", service: "turn_on", data: {}, target: { entity_id: "scene.movie" } }]);
  });
});

describe("a hand-built group", () => {
  it("leaves a garage door and a gate out of a blinds group", async () => {
    const { hass, calls } = make();
    const group = await mount("wallview-group", { entities: ["cover.blinds", "cover.garage", "cover.gate", "cover.shutter"] }, hass);
    group.onTap({ dataset: { press: "close" } });
    expect(calls).toEqual([{ domain: "cover", service: "close_cover", data: {}, target: { entity_id: ["cover.blinds", "cover.shutter"] } }]);
  });

  it("sends nothing when only door-like covers remain", async () => {
    const { hass, calls } = make();
    const group = await mount("wallview-group", { entities: ["cover.garage", "cover.gate"] }, hass);
    for (const press of ["open", "close", "stop"]) group.onTap({ dataset: { press } });
    expect(calls).toEqual([]);
  });

  it("rechecks the device class at the time of the call", async () => {
    const { hass, calls } = make();
    const group = await mount("wallview-group", { entities: ["cover.blinds", "cover.shutter"] }, hass);
    group.hass = { ...hass, states: { ...hass.states, "cover.shutter": { ...hass.states["cover.shutter"], attributes: { ...hass.states["cover.shutter"].attributes, device_class: "garage" } } } };
    await group.updateComplete;
    group.onTap({ dataset: { press: "open" } });
    expect(calls).toEqual([{ domain: "cover", service: "open_cover", data: {}, target: { entity_id: ["cover.blinds"] } }]);
  });

  it("calls only members of the first member's domain", async () => {
    const { hass, calls } = make();
    const group = await mount("wallview-group", { entities: ["light.desk", "scene.movie", "cover.garage", "script.night"] }, hass);
    group.onTap({ dataset: { press: "body" } });
    expect(calls).toEqual([{ domain: "light", service: "turn_on", data: {}, target: { entity_id: ["light.desk"] } }]);
  });

  it("refuses a group of scenes, which need a hold", () => {
    const group = document.createElement("wallview-group") as Card;
    expect(() => group.setConfig({ type: "custom:wallview-group", entities: ["scene.movie", "script.night"] })).toThrow();
  });

  it("keeps a group of another ordinary on and off domain working", async () => {
    const { hass, calls } = make();
    const group = await mount("wallview-group", { entities: ["humidifier.room", "humidifier.bath", "light.lamp"] }, hass);
    group.onTap({ dataset: { press: "body" } });
    expect(calls).toEqual([{ domain: "humidifier", service: "turn_off", data: {}, target: { entity_id: ["humidifier.bath"] } }]);
  });

  it.each([["scene.movie"], ["script.night"], ["lock.front"], ["alarm_control_panel.house"]])("refuses a group that starts with %s", (first) => {
    const group = document.createElement("wallview-group") as Card;
    expect(() => group.setConfig({ type: "custom:wallview-group", entities: [first, "light.lamp"] })).toThrow();
  });

  it("suggests entities that pass its own validation", () => {
    const { hass } = make();
    const stub = (hass: HomeAssistant) => (customElements.get("wallview-group") as unknown as { getStubConfig(hass: HomeAssistant): { entities: string[] } }).getStubConfig(hass);
    const noLights = { ...hass, states: Object.fromEntries(Object.entries(hass.states).filter(([id]) => !id.startsWith("light."))) };
    const only = { ...hass, states: Object.fromEntries(Object.entries(hass.states).filter(([id]) => id.startsWith("scene.") || id.startsWith("script."))) };
    const group = document.createElement("wallview-group") as Card;
    for (const home of [hass, noLights]) {
      const config = stub(home);
      expect(config.entities.length).toBeGreaterThan(0);
      expect(() => group.setConfig({ type: "custom:wallview-group", ...config })).not.toThrow();
    }
    expect(stub(only).entities).toEqual([]);
  });
});

describe("a pointer on a group's blind button", () => {
  const setClass = (hass: HomeAssistant, id: string, device_class: string): HomeAssistant => ({
    ...hass,
    states: { ...hass.states, [id]: { ...hass.states[id], attributes: { ...hass.states[id].attributes, device_class } } },
  });

  it("does not turn Stop into Open when the moving member leaves the group during the touch", async () => {
    const { hass, calls } = make();
    const group = await mount("wallview-group", { entities: ["cover.left", "cover.right"] }, hass);
    vi.advanceTimersByTime(700);
    await group.updateComplete;
    const button = () => group.shadowRoot!.querySelector<HTMLElement>(".btns button")!;
    expect(button().dataset.press).toBe("stop");
    button().dispatchEvent(pointer("pointerdown"));
    vi.advanceTimersByTime(100);
    group.hass = setClass(hass, "cover.left", "garage");
    await group.updateComplete;
    expect(button().dataset.press).toBe("open");
    button().dispatchEvent(pointer("pointerup"));
    vi.advanceTimersByTime(200);
    expect(calls).toEqual([]);
  });

  it("still sends what the finger went down on", async () => {
    const { hass, calls } = make();
    const group = await mount("wallview-group", { entities: ["cover.left", "cover.right"] }, hass);
    vi.advanceTimersByTime(700);
    await group.updateComplete;
    const button = group.shadowRoot!.querySelector<HTMLElement>(".btns button")!;
    button.dispatchEvent(pointer("pointerdown"));
    vi.advanceTimersByTime(100);
    button.dispatchEvent(pointer("pointerup"));
    vi.advanceTimersByTime(200);
    expect(calls).toEqual([{ domain: "cover", service: "stop_cover", data: {}, target: { entity_id: ["cover.left", "cover.right"] } }]);
  });
});

describe("the group list", () => {
  it("does not run a scene or open a garage door from a light row", async () => {
    const { hass, calls } = make();
    const list = (await mount("wallview-list-impl", { entity: "", entities: ["light.desk", "scene.movie", "cover.garage"] }, hass)) as Card & { onPress(action: string): void };
    list.onPress("row:scene.movie");
    list.onPress("row:cover.garage");
    expect(calls).toEqual([]);
  });

  type List = Card & { onPress(action: string): void };
  const control = (list: Card, prefix: string) => (list.shadowRoot!.querySelector(`[data-press^="${prefix}"]`) as HTMLElement).dataset.press!;

  it("toggles a light row from its rendered control", async () => {
    const { hass, calls } = make();
    const list = (await mount("wallview-list-impl", { entity: "", entities: ["light.lamp", "light.desk"] }, hass)) as List;
    list.onPress(control(list, "row:light.desk"));
    expect(calls).toEqual([{ domain: "light", service: "turn_on", data: {}, target: { entity_id: "light.desk" } }]);
  });

  it("opens the details of a blind from its rendered row", async () => {
    const { hass } = make();
    const list = (await mount("wallview-list-impl", { entity: "", entities: ["cover.blinds", "cover.shutter"] }, hass)) as List;
    const opened: unknown[] = [];
    list.addEventListener("wallview-details", (event) => opened.push((event as CustomEvent).detail.config.entity));
    list.onPress(control(list, "row:cover.blinds"));
    expect(opened).toEqual(["cover.blinds"]);
  });

  it("opens the details of the entity after more", async () => {
    const { hass } = make();
    const list = (await mount("wallview-list-impl", { entity: "", entities: ["light.lamp"] }, { ...hass, states: { ...hass.states, "light.lamp": { ...hass.states["light.lamp"], attributes: { supported_color_modes: ["color_temp"] } } } })) as List;
    const opened: unknown[] = [];
    list.addEventListener("wallview-details", (event) => opened.push((event as CustomEvent).detail.config.entity));
    list.onPress(control(list, "more:"));
    expect(opened).toEqual(["light.lamp"]);
  });

  it("turns off a switch group with the switch service", async () => {
    const { hass, calls } = make();
    const list = (await mount("wallview-list-impl", { entity: "", entities: ["switch.pump", "switch.heater"] }, hass)) as List;
    list.onPress(control(list, "all-off"));
    expect(calls).toEqual([{ domain: "switch", service: "turn_off", data: {}, target: { entity_id: ["switch.pump"] } }]);
  });
});

describe("a held tile never leaves its fill behind", () => {
  const filled = (tile: Card) => tileOf(tile).hasAttribute("data-holding");

  it("clears it after an early lift, a swipe and a second finger", async () => {
    const { hass, calls } = make();
    const tile = await mount("wallview-tile", { entity: "scene.movie", hold: true }, hass);
    const node = tileOf(tile);
    node.dispatchEvent(pointer("pointerdown"));
    expect(filled(tile)).toBe(true);
    vi.advanceTimersByTime(200);
    node.dispatchEvent(pointer("pointerup"));
    expect(filled(tile)).toBe(false);
    node.dispatchEvent(pointer("pointerdown"));
    document.dispatchEvent(pointer("pointermove", { clientX: 80, clientY: 20 }));
    expect(filled(tile)).toBe(false);
    node.dispatchEvent(pointer("pointerup", { clientX: 80 }));
    node.dispatchEvent(pointer("pointerdown"));
    expect(filled(tile)).toBe(true);
    document.body.dispatchEvent(pointer("pointerdown", { pointerId: 2, isPrimary: false }));
    expect(filled(tile)).toBe(false);
    vi.advanceTimersByTime(3000);
    expect(calls).toEqual([]);
  });
});

describe("a held tile reads the state at the finger down", () => {
  it("does not run a scene that another client ran during the hold", async () => {
    const { hass, calls } = make();
    const tile = await mount("wallview-tile", { entity: "scene.movie", hold: true }, hass);
    tileOf(tile).dispatchEvent(pointer("pointerdown"));
    vi.advanceTimersByTime(500);
    tile.hass = { ...hass, states: { ...hass.states, "scene.movie": { ...hass.states["scene.movie"], state: "2026-12-02T00:00:09Z" } } };
    await tile.updateComplete;
    vi.advanceTimersByTime(2000);
    expect(calls).toEqual([]);
  });
});

describe("a late reply of an earlier run", () => {
  const flush = async () => {
    for (let i = 0; i < 6; i++) await Promise.resolve();
  };

  const deferred = (hass: HomeAssistant) => {
    const replies: { resolve(): void; reject(): void }[] = [];
    hass.callService = (async () => new Promise<void>((resolve, reject) => replies.push({ resolve, reject }))) as HomeAssistant["callService"];
    return replies;
  };

  const tap = (node: HTMLElement) => {
    node.dispatchEvent(pointer("pointerdown"));
    vi.advanceTimersByTime(50);
    node.dispatchEvent(pointer("pointerup"));
    vi.advanceTimersByTime(60);
  };

  it.each([["resolve"], ["reject"]] as const)("does not clear the timer of the next run on a tile (%s)", async (how) => {
    const { hass } = make();
    const replies = deferred(hass);
    const tile = await mount("wallview-tile", { entity: "scene.movie" }, hass);
    tap(tileOf(tile));
    vi.advanceTimersByTime(5000);
    vi.advanceTimersByTime(4100);
    tap(tileOf(tile));
    expect(replies.length).toBe(2);
    replies[0][how]();
    await flush();
    await tile.updateComplete;
    const text = () => tile.shadowRoot!.textContent!;
    expect(text()).not.toContain("Done");
    expect(text()).not.toContain("Not responding");
    replies[1].resolve();
    await flush();
    await tile.updateComplete;
    expect(text()).toContain("Done");
  });

  it("does not show the result for another entity after a retarget", async () => {
    const { hass } = make();
    const replies = deferred(hass);
    const tile = await mount("wallview-tile", { entity: "scene.movie" }, hass);
    tap(tileOf(tile));
    tile.setConfig({ type: "custom:wallview-tile", entity: "scene.evening" });
    await tile.updateComplete;
    replies[0].resolve();
    await flush();
    await tile.updateComplete;
    expect(tile.shadowRoot!.textContent).not.toContain("Done");
  });

  it("keeps one hint timer however often a hold is released early", async () => {
    const { hass } = make();
    const tile = await mount("wallview-tile", { entity: "scene.movie", hold: true }, hass);
    const node = tileOf(tile);
    const early = () => {
      node.dispatchEvent(pointer("pointerdown"));
      vi.advanceTimersByTime(100);
      node.dispatchEvent(pointer("pointerup"));
    };
    early();
    const once = vi.getTimerCount();
    early();
    early();
    expect(vi.getTimerCount()).toBe(once);
  });

  it.each([["resolve"], ["reject"]] as const)("does not clear the timer of the next run on Home (%s)", async (how) => {
    const { hass } = make();
    const replies = deferred(hass);
    const home = await mount("wallview-home", { scenes: ["scene.evening", "scene.movie"] }, hass);
    const scene = () => home.shadowRoot!.querySelector<HTMLElement>('[data-press="scene:scene.evening"]')!;
    tap(scene());
    vi.advanceTimersByTime(5000);
    vi.advanceTimersByTime(4100);
    tap(scene());
    expect(replies.length).toBe(2);
    replies[0][how]();
    await flush();
    await home.updateComplete;
    expect(scene().classList.contains("done")).toBe(false);
    expect(scene().classList.contains("failed")).toBe(false);
    replies[1].resolve();
    await flush();
    await home.updateComplete;
    expect(scene().classList.contains("done")).toBe(true);
  });
});

describe("feedback of a tile and of Home follows the run it belongs to", () => {
  const flush = async () => {
    for (let i = 0; i < 6; i++) await Promise.resolve();
  };

  const deferred = (hass: HomeAssistant) => {
    const replies: { resolve(): void; reject(): void }[] = [];
    hass.callService = (async () => new Promise<void>((resolve, reject) => replies.push({ resolve, reject }))) as HomeAssistant["callService"];
    return replies;
  };

  const tap = (node: HTMLElement) => {
    node.dispatchEvent(pointer("pointerdown"));
    vi.advanceTimersByTime(50);
    node.dispatchEvent(pointer("pointerup"));
    vi.advanceTimersByTime(60);
  };

  it("clears a hint that was showing when the tile is removed and put back", async () => {
    const { hass } = make();
    const tile = await mount("wallview-tile", { entity: "scene.movie", hold: true }, hass);
    const node = tileOf(tile);
    node.dispatchEvent(pointer("pointerdown"));
    vi.advanceTimersByTime(100);
    node.dispatchEvent(pointer("pointerup"));
    await tile.updateComplete;
    expect(tile.shadowRoot!.textContent).toContain("Hold");
    tile.remove();
    document.body.append(tile);
    await tile.updateComplete;
    vi.advanceTimersByTime(100);
    await tile.updateComplete;
    expect(tile.shadowRoot!.textContent).not.toContain("Hold");
  });

  it("shows a successful retry at once after a failure", async () => {
    const { hass } = make();
    const replies = deferred(hass);
    const tile = await mount("wallview-tile", { entity: "scene.movie" }, hass);
    tap(tileOf(tile));
    vi.advanceTimersByTime(5000);
    await tile.updateComplete;
    expect(tile.shadowRoot!.textContent).toContain("Not responding");
    tap(tileOf(tile));
    expect(replies.length).toBe(2);
    replies[1].resolve();
    await flush();
    await tile.updateComplete;
    const text = tile.shadowRoot!.textContent!;
    expect(text).toContain("Done");
    expect(text).not.toContain("Not responding");
  });

  const home = (hass: HomeAssistant, extra: Record<string, unknown> = {}) => mount("wallview-home", { scenes: ["scene.evening", "scene.movie"], ...extra }, hass);
  const scene = (card: Card, id = "scene.evening") => card.shadowRoot!.querySelector<HTMLElement>(`[data-press="scene:${id}"]`)!;

  it("rejects a held tile retargeted before render", async () => {
    const { hass, calls } = make();
    const card = await mount("wallview-tile", { entity: "scene.movie", hold: true }, hass);
    card.setConfig({ type: "custom:wallview-tile", entity: "scene.evening", hold: true });
    tileOf(card).dispatchEvent(pointer("pointerdown"));
    await card.updateComplete;
    vi.advanceTimersByTime(1200);
    expect(calls).toEqual([]);
  });

  it.each(["scene.movie", "script.night"])("keeps a pending scene when the other entry is %s", async (other) => {
    const { hass } = make();
    const replies = deferred(hass);
    const card = await home(hass);
    tap(scene(card));
    card.setConfig({ type: "custom:wallview-home", scenes: ["scene.evening", other] });
    await card.updateComplete;
    tap(scene(card));
    expect(replies).toHaveLength(1);
    replies[0].resolve();
    await flush();
    expect(scene(card).classList.contains("done")).toBe(true);
  });

  it.each(["home", "tile", "tile without render"])("discards a late reply when the entity disappears on %s", async (kind) => {
    const { hass } = make();
    const replies = deferred(hass);
    const card = kind === "home" ? await home(hass) : await mount("wallview-tile", { entity: "scene.evening" }, hass);
    tap(kind === "home" ? scene(card) : tileOf(card));
    const states = { ...hass.states };
    delete states["scene.evening"];
    card.hass = { ...hass, states };
    if (kind !== "tile without render") await card.updateComplete;
    card.hass = hass;
    await card.updateComplete;
    replies[0].resolve();
    await flush();
    expect(card.shadowRoot!.querySelector(".done")).toBeNull();
    expect(card.shadowRoot!.textContent).not.toContain("Done");
  });

  it("clears completed Home feedback on remount", async () => {
    const { hass } = make();
    const card = await home(hass);
    tap(scene(card));
    await flush();
    expect(scene(card).classList.contains("done")).toBe(true);
    card.remove();
    document.body.append(card);
    await card.updateComplete;
    expect(scene(card).classList.contains("done")).toBe(false);
  });

  it("ignores the reply of a Home run after the card was removed and put back", async () => {
    const { hass } = make();
    const replies = deferred(hass);
    const card = await home(hass);
    tap(scene(card));
    card.remove();
    document.body.append(card);
    await card.updateComplete;
    replies[0].resolve();
    await flush();
    await card.updateComplete;
    expect(scene(card).classList.contains("done")).toBe(false);
    expect(scene(card).classList.contains("pending")).toBe(false);
  });

  it("ignores the reply of a Home run whose scene left the card", async () => {
    const { hass } = make();
    const replies = deferred(hass);
    const card = await home(hass);
    tap(scene(card));
    card.setConfig({ type: "custom:wallview-home", scenes: ["scene.movie"] });
    card.setConfig({ type: "custom:wallview-home", scenes: ["scene.evening", "scene.movie"] });
    await card.updateComplete;
    replies[0].resolve();
    await flush();
    await card.updateComplete;
    expect(scene(card).classList.contains("done")).toBe(false);
    expect(scene(card).classList.contains("pending")).toBe(false);
  });

  it("shows a successful Home retry at once after a failure", async () => {
    const { hass } = make();
    const replies = deferred(hass);
    const card = await home(hass);
    tap(scene(card));
    vi.advanceTimersByTime(5000);
    await card.updateComplete;
    expect(scene(card).classList.contains("failed")).toBe(true);
    tap(scene(card));
    await card.updateComplete;
    expect(scene(card).classList.contains("failed")).toBe(false);
    replies[1].resolve();
    await flush();
    await card.updateComplete;
    expect(scene(card).classList.contains("done")).toBe(true);
    expect(scene(card).classList.contains("failed")).toBe(false);
  });

  it("keeps one hint timer on Home however often a hold is released early", async () => {
    const { hass } = make();
    const card = await home(hass, { hold_scenes: ["scene.evening"] });
    const early = () => {
      scene(card).dispatchEvent(pointer("pointerdown"));
      vi.advanceTimersByTime(100);
      scene(card).dispatchEvent(pointer("pointerup"));
    };
    early();
    const once = vi.getTimerCount();
    early();
    early();
    expect(vi.getTimerCount()).toBe(once);
  });
});
