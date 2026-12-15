import { afterEach, describe, expect, it, vi } from "vitest";
import "../src/index";
import "../src/panel";
import "../src/details/index";
import { orderedModes, sameTarget, stepTarget } from "../src/details/climate";
import { angleToLevel, levelToAngle, tapStep } from "../src/details/dimmer";
import { mediaPosition } from "../src/details/media";
import { Expect } from "../src/details/shared";
import type { HomeAssistant } from "../src/hass";
import { fakeHass } from "./fake-hass";

type Panel = HTMLElement & { hass: HomeAssistant; panel: unknown; jump(i: number): void };

const settle = async (rounds = 5) => {
  for (let i = 0; i < rounds; i++) await new Promise((r) => setTimeout(r, 20));
};

const home = () =>
  fakeHass({
    areas: [
      ["living_room", "Living room"],
      ["kitchen", "Kitchen"],
    ],
    entities: [
      { id: "light.ceiling", area: "living_room", state: "on", attributes: { brightness: 128, supported_color_modes: ["color_temp"] } },
      { id: "light.lamp", area: "living_room", state: "off", attributes: { supported_color_modes: ["onoff"] } },
      { id: "climate.kitchen", area: "kitchen", state: "heat", attributes: { temperature: 21, current_temperature: 20, hvac_modes: ["off", "heat"] } },
      { id: "climate.floor", area: "kitchen", state: "heat", attributes: { temperature: 26, current_temperature: 24, hvac_modes: ["heat"] } },
      { id: "water_heater.boiler", area: "kitchen", state: "eco", attributes: { temperature: 50 } },
      { id: "lock.front", area: "kitchen", state: "locked", attributes: { code_format: "^\\d{4}$" } },
      { id: "media_player.speaker", area: "kitchen", state: "playing", attributes: { supported_features: 16385 } },
    ],
  });

type Calls = { domain: string; service: string; data: Record<string, unknown>; target: unknown }[];

const recording = (hass: HomeAssistant): Calls => {
  const calls: Calls = [];
  hass.callService = async (domain, service, data, target) => {
    calls.push({ domain, service, data: data ?? {}, target });
    return undefined;
  };
  return calls;
};

const details = (panel: Panel, config: Record<string, unknown>): CustomEvent => {
  const event = new CustomEvent("wallview-details", { cancelable: true, detail: { config: { type: "custom:wallview-tile", ...config } } });
  panel.dispatchEvent(event);
  return event;
};

type Detail = HTMLElement & { updateComplete: Promise<boolean>; onPress(action: string): void; hass: HomeAssistant; shadowRoot: ShadowRoot };

const top = (panel: Panel): Detail =>
  openOverlays(panel)
    .map((o) => o as HTMLElement)
    .sort((a, b) => Number(a.style.zIndex) - Number(b.style.zIndex))
    .at(-1)!.firstElementChild as Detail;

const closeTop = (panel: Panel) => top(panel).dispatchEvent(new CustomEvent("wallview-close", { bubbles: true, composed: true }));

const mount = async (hass: HomeAssistant): Promise<Panel> => {
  const panel = document.createElement("wallview-panel-impl") as Panel;
  panel.panel = { component_name: "custom", url_path: "wallview", config: { version: "test" } };
  panel.hass = hass;
  document.body.append(panel);
  await settle();
  return panel;
};

const openOverlays = (panel: Panel) => [...panel.shadowRoot!.querySelectorAll(".ov.open")];

afterEach(() => {
  document.body.replaceChildren();
});

describe("dimmer geometry", () => {
  it("maps levels to the 270° arc and back", () => {
    expect(levelToAngle(1)).toBe(135);
    expect(levelToAngle(100)).toBe(405);
    expect(Math.round(angleToLevel(270))).toBe(51);
    expect(angleToLevel(135)).toBe(1);
    expect(angleToLevel(80)).toBe(100);
    expect(angleToLevel(100)).toBe(1);
  });

  it("moves one step towards the touch, never jumps", () => {
    expect(tapStep(40, 90)).toBe(50);
    expect(tapStep(40, 10)).toBe(30);
    expect(tapStep(8, 1)).toBe(1);
    expect(tapStep(94, 100)).toBe(100);
  });

  it("ignores a tap on the knob itself", () => {
    expect(tapStep(40, 43)).toBeUndefined();
    expect(tapStep(40, 36)).toBeUndefined();
    expect(tapStep(40, 45)).toBe(50);
  });
});

describe("climate steps and modes", () => {
  it("steps within the limits on the step grid", () => {
    expect(stepTarget(21, 0.5, 1, 7, 35)).toBe(21.5);
    expect(stepTarget(21.3, 0.5, -1, 7, 35)).toBe(21);
    expect(stepTarget(35, 0.5, 1, 7, 35)).toBe(35);
  });

  it("keeps tenth steps free of float noise and confirms within half a step", () => {
    for (let tenths = 150; tenths < 280; tenths++) {
      const value = tenths / 10;
      expect(stepTarget(value, 0.1, 1, 7, 35)).toBe((tenths + 1) / 10);
      expect(stepTarget(value, 0.1, -1, 7, 35)).toBe((tenths - 1) / 10);
    }
    expect(sameTarget(16.4, 16.4, 0.1)).toBe(true);
    expect(sameTarget("21.5", 21.5, 0.5)).toBe(true);
    expect(sameTarget(16.5, 16.4, 0.1)).toBe(false);
  });

  it("orders modes with unknown ones last", () => {
    expect(orderedModes(["cool", "custom", "off", "heat"])).toEqual(["off", "heat", "cool", "custom"]);
  });
});

describe("media progress", () => {
  it("advances while playing and stops at the duration", () => {
    const now = Date.parse("2026-12-02T10:00:10Z");
    const attributes = { media_position: 100, media_position_updated_at: "2026-12-02T10:00:00Z", media_duration: 105 };
    expect(mediaPosition(attributes, true, now)).toBe(105);
    expect(mediaPosition(attributes, false, now)).toBe(100);
    expect(mediaPosition({}, true, now)).toBeUndefined();
  });
});

describe("overlays in the panel", () => {
  it("opens the dimmer for a light with details and closes it again", async () => {
    const panel = await mount(home());
    panel.dispatchEvent(new CustomEvent("wallview-details", { cancelable: true, detail: { config: { type: "custom:wallview-tile", entity: "light.ceiling" }, areaName: "Living room" } }));
    await settle();
    expect(openOverlays(panel).map((o) => o.firstElementChild!.localName)).toEqual(["wallview-dimmer-impl"]);
    openOverlays(panel)[0].firstElementChild!.dispatchEvent(new CustomEvent("wallview-close", { bubbles: true, composed: true }));
    await settle();
    expect(openOverlays(panel)).toHaveLength(0);
  });

  it("leaves on/off lights to the tile and other entities to Home Assistant", async () => {
    const panel = await mount(home());
    const event = new CustomEvent("wallview-details", { cancelable: true, detail: { config: { type: "custom:wallview-tile", entity: "light.lamp" } } });
    panel.dispatchEvent(event);
    await settle();
    expect(event.defaultPrevented).toBe(false);
    expect(openOverlays(panel)).toHaveLength(0);
  });

  it("holds back page updates while an overlay is open and hands them out after", async () => {
    const hass = home();
    const panel = await mount(hass);
    panel.jump(1);
    await settle();
    panel.dispatchEvent(new CustomEvent("wallview-details", { cancelable: true, detail: { config: { type: "custom:wallview-tile", entity: "climate.kitchen" } } }));
    await settle();
    const next = { ...hass, states: { ...hass.states, "light.lamp": { ...hass.states["light.lamp"], state: "on" } } };
    panel.hass = next;
    await settle();
    const lamp = [...panel.shadowRoot!.querySelectorAll("wallview-tile")].find((t) => (t as unknown as { config: { entity: string } }).config.entity === "light.lamp") as unknown as { hass: HomeAssistant };
    expect(lamp.hass).not.toBe(next);
    panel.dispatchEvent(new CustomEvent("wallview-close-overlays"));
    await settle();
    expect(lamp.hass).toBe(next);
  });

  it("jumps to a room from the room index", async () => {
    const panel = await mount(home());
    panel.dispatchEvent(new CustomEvent("wallview-index"));
    await settle();
    const rooms = openOverlays(panel)[0].firstElementChild as HTMLElement & { config: { rooms: { page: number; name: string }[] } };
    expect(rooms.config.rooms.map((r) => r.name)).toEqual(["Home", "Living room", "Kitchen"]);
    rooms.dispatchEvent(new CustomEvent("wallview-jump", { bubbles: true, composed: true, detail: { page: 2 } }));
    await settle();
    expect(openOverlays(panel)).toHaveLength(0);
  });

  it("sends a pending value to its own device before the screen shows another one", async () => {
    const hass = home();
    const calls = recording(hass);
    const panel = await mount(hass);
    details(panel, { entity: "climate.kitchen" });
    await settle();
    top(panel).onPress("plus");
    closeTop(panel);
    await settle();
    details(panel, { entity: "climate.floor" });
    await settle();
    expect(calls).toEqual([{ domain: "climate", service: "set_temperature", data: { temperature: 21.5 }, target: { entity_id: "climate.kitchen" } }]);
    expect(top(panel).shadowRoot.querySelector(".num")!.textContent).toBe("26.0°");
    expect(top(panel).shadowRoot.querySelector(".mode")).not.toBeNull();
  });

  it("keeps cached overlays in place instead of moving them", async () => {
    const panel = await mount(home());
    details(panel, { entity: "light.ceiling" });
    await settle();
    const element = top(panel);
    const wrap = element.parentElement!;
    const position = () => [...wrap.parentElement!.children].indexOf(wrap);
    const before = position();
    closeTop(panel);
    details(panel, { entity: "climate.kitchen" });
    await settle();
    details(panel, { entity: "light.ceiling" });
    await settle();
    expect(top(panel)).toBe(element);
    expect(position()).toBe(before);
    expect(openOverlays(panel)).toHaveLength(2);
    expect(Number(wrap.style.zIndex)).toBe(2);
  });

  it("leaves water heaters and coded locks to Home Assistant", async () => {
    const panel = await mount(home());
    expect(details(panel, { entity: "water_heater.boiler" }).defaultPrevented).toBe(false);
    expect(details(panel, { entity: "lock.front" }).defaultPrevented).toBe(false);
    await settle();
    expect(openOverlays(panel)).toHaveLength(0);
  });

  it("creates the overlays in idle time before the first open", async () => {
    const panel = await mount(home());
    await settle(40);
    const kinds = [...panel.shadowRoot!.querySelectorAll(".ov")].map((o) => o.firstElementChild!.localName);
    expect(kinds.sort()).toEqual(["wallview-climate-impl", "wallview-cover-impl", "wallview-dimmer-impl", "wallview-list-impl", "wallview-lock-impl", "wallview-media-impl", "wallview-rooms-impl"]);
    expect(openOverlays(panel)).toHaveLength(0);
  });

  it("pauses the page under an overlay and runs the media clock only while its screen is open", async () => {
    const panel = await mount(home());
    const homeCard = panel.shadowRoot!.querySelector("wallview-home") as unknown as { paused: boolean };
    details(panel, { entity: "media_player.speaker" });
    await settle();
    const media = top(panel) as unknown as { ticker: number };
    expect(homeCard.paused).toBe(true);
    expect(media.ticker).not.toBe(0);
    closeTop(panel);
    await settle();
    expect(homeCard.paused).toBe(false);
    expect(media.ticker).toBe(0);
  });

  it("notices the display turning off while an overlay is open", async () => {
    const hass = home();
    hass.states["light.display"] = { entity_id: "light.display", state: "on", attributes: {}, last_changed: "", last_updated: "" };
    hass.entities["light.display"] = { entity_id: "light.display", name: "Display", device_id: "panel", hidden: true };
    history.replaceState(null, "", "/wallview?panel=panel");
    try {
      const panel = await mount(hass);
      details(panel, { entity: "media_player.speaker" });
      await settle();
      const media = top(panel) as unknown as { ticker: number };
      expect(media.ticker).not.toBe(0);
      panel.hass = { ...hass, states: { ...hass.states, "light.display": { ...hass.states["light.display"], state: "off" } } };
      await settle();
      expect(media.ticker).toBe(0);
    } finally {
      history.replaceState(null, "", "/");
    }
  });

  it("refreshes the room index while it is open", async () => {
    const hass = home();
    const panel = await mount(hass);
    panel.dispatchEvent(new CustomEvent("wallview-index"));
    await settle();
    const next = { ...hass, states: { ...hass.states, "light.lamp": { ...hass.states["light.lamp"], state: "on" } } };
    panel.hass = next;
    await settle(30);
    expect(top(panel).hass).toBe(next);
  });

  it("shows a pending look for Turn off in the group list", async () => {
    const hass = home();
    const calls = recording(hass);
    const panel = await mount(hass);
    panel.dispatchEvent(new CustomEvent("wallview-details", { cancelable: true, detail: { config: { type: "custom:wallview-group", entities: ["light.ceiling", "light.lamp"] } } }));
    await settle();
    top(panel).onPress("all-off");
    await settle();
    expect(calls).toEqual([{ domain: "light", service: "turn_off", data: {}, target: { entity_id: ["light.ceiling"] } }]);
    expect(top(panel).shadowRoot.querySelectorAll(".s.pending")).toHaveLength(1);
  });

  it("shows a detail card in a panel view as a tile and rejects elements that are no cards", async () => {
    const hass = home();
    hass.connection.sendMessagePromise = async () =>
      ({
        views: [
          {
            type: "custom:wallview-view",
            title: "A",
            cards: [
              { type: "custom:wallview-dimmer", entity: "light.ceiling" },
              { type: "custom:wallview-view", entity: "light.lamp" },
            ],
          },
        ],
      }) as never;
    const panel = document.createElement("wallview-panel-impl") as Panel;
    panel.panel = { component_name: "custom", url_path: "wallview", config: { version: "test" } };
    history.replaceState(null, "", "/wallview/dashboard-own");
    panel.hass = hass;
    document.body.append(panel);
    await settle();
    const page = panel.shadowRoot!.querySelector(".page")!;
    expect(page.querySelector("wallview-tile")).not.toBeNull();
    expect(page.querySelector("wallview-unsupported")).not.toBeNull();
    history.replaceState(null, "", "/");
  });
});

describe("detail screens on their own", () => {
  const standalone = async (tag: string, hass: HomeAssistant, entity: string) => {
    const element = document.createElement(tag) as Detail & { setConfig(c: unknown): void };
    element.setConfig({ entity });
    element.hass = hass;
    document.body.append(element);
    await settle();
    return element;
  };

  it("shows On without a level it has seen while turning a light on", async () => {
    const hass = home();
    hass.states["light.ceiling"] = { ...hass.states["light.ceiling"], state: "off", attributes: { supported_color_modes: ["brightness"] } };
    const element = await standalone("wallview-dimmer-impl", hass, "light.ceiling");
    element.onPress("power");
    await settle();
    expect(element.shadowRoot.querySelector(".value")!.textContent).toBe("On");
  });

  const volumeControl = async () => {
    const hass = home();
    const calls = recording(hass);
    const id = "media_player.speaker";
    hass.states[id] = { ...hass.states[id], attributes: { supported_features: 4, volume_level: 0.4 } };
    const element = await standalone("wallview-media-impl", hass, id);
    const slider = element.shadowRoot.querySelector<HTMLElement>(".vol")!;
    slider.setPointerCapture = vi.fn();
    const pointer = (type: string, clientX = 0, pointerId = 1) =>
      slider.dispatchEvent(new PointerEvent(type, { isPrimary: true, clientX, pointerId }));
    return { calls, element, slider, pointer, hass, id };
  };

  it.each(["feature", "entity", "card", "lift"])("handles a queued volume change on %s", async (end) => {
    const { calls, element, slider, pointer, hass, id } = await volumeControl();
    vi.useFakeTimers();
    try {
      pointer("pointerdown");
      pointer("pointermove", 30);
      pointer("pointermove", 60);
      expect(calls).toHaveLength(1);
      if (end === "card") element.remove();
      else {
        const states = { ...hass.states };
        if (end === "entity") delete states[id];
        if (end === "feature") states[id] = { ...states[id], attributes: { supported_features: 0 } };
        element.hass = { ...hass, states };
        await element.updateComplete;
      }
      expect(slider.isConnected).toBe(end === "lift");
      if (end === "lift") {
        pointer("pointerup", 60);
        pointer("lostpointercapture");
        expect(calls[1].data.volume_level).toBe(0.65);
      }
      vi.advanceTimersByTime(500);
      expect(calls).toHaveLength(end === "lift" ? 2 : 1);
    } finally {
      vi.useRealTimers();
    }
  });

  it.each(["pointercancel", "lostpointercapture"])("discards volume taps and queued changes on %s", async (end) => {
    const { calls, slider, pointer } = await volumeControl();
    vi.useFakeTimers();
    try {
      pointer("pointerdown");
      pointer(end);
      pointer("pointerup");
      expect(calls).toHaveLength(0);

      pointer("pointerdown");
      pointer("pointermove", 30);
      pointer("pointermove", 60);
      expect(calls).toHaveLength(1);
      pointer(end);
      vi.advanceTimersByTime(500);
      expect(calls).toHaveLength(1);
      expect(slider.querySelector(".n")!.textContent).toBe("40");

      pointer("pointerdown");
      pointer(end, 0, 2);
      pointer("pointerup", 100);
      expect(calls.map((call) => call.service)).toEqual(["volume_set", "volume_set"]);
      expect(calls[1].data.volume_level).toBe(0.45);
    } finally {
      vi.useRealTimers();
    }
  });

  it("stops a playing player that cannot pause", async () => {
    const hass = home();
    const calls = recording(hass);
    hass.states["media_player.speaker"] = { ...hass.states["media_player.speaker"], attributes: { supported_features: 4096 | 16384 } };
    const element = await standalone("wallview-media-impl", hass, "media_player.speaker");
    expect(element.shadowRoot.querySelector<HTMLButtonElement>("button.p")!.disabled).toBe(false);
    element.onPress("play");
    await settle();
    expect(calls.map((c) => c.service)).toEqual(["media_stop"]);
  });

  it("have no back arrow outside the panel", async () => {
    const element = document.createElement("wallview-dimmer-impl") as Detail & { setConfig(c: unknown): void };
    element.setConfig({ entity: "light.ceiling" });
    element.hass = home();
    document.body.append(element);
    await settle();
    expect(element.shadowRoot.querySelector(".back")).toBeNull();
  });
});

describe("expected states", () => {
  it("fails after 5 s, shows the failure for 4 s and clears it on a late confirmation", () => {
    vi.useFakeTimers();
    try {
      const updates: number[] = [];
      const expectation = new Expect(() => updates.push(Date.now()));
      let confirmed = false;
      expectation.set("power", () => confirmed);
      expect(expectation.has("power")).toBe(true);
      vi.advanceTimersByTime(5000);
      expect(expectation.has("power")).toBe(false);
      expect(expectation.failed).toBe(true);
      confirmed = true;
      expectation.check({} as HomeAssistant);
      expect(expectation.failed).toBe(false);
      confirmed = false;
      expectation.set("power", () => confirmed);
      vi.advanceTimersByTime(4000);
      expectation.extend("power");
      vi.advanceTimersByTime(4000);
      expect(expectation.has("power")).toBe(true);
      vi.advanceTimersByTime(1000);
      expect(expectation.failed).toBe(true);
      vi.advanceTimersByTime(4000);
      expect(expectation.failed).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });
});
