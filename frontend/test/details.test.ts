import { afterEach, describe, expect, it } from "vitest";
import "../src/index";
import "../src/panel";
import "../src/details/index";
import { orderedModes, stepTarget } from "../src/details/climate";
import { angleToLevel, levelToAngle, tapStep } from "../src/details/dimmer";
import { mediaPosition } from "../src/details/media";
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
    ],
  });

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
    expect(tapStep(5, 1)).toBe(1);
    expect(tapStep(95, 100)).toBe(100);
  });
});

describe("climate steps and modes", () => {
  it("steps within the limits on the step grid", () => {
    expect(stepTarget(21, 0.5, 1, 7, 35)).toBe(21.5);
    expect(stepTarget(21.3, 0.5, -1, 7, 35)).toBe(21);
    expect(stepTarget(35, 0.5, 1, 7, 35)).toBe(35);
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
});
