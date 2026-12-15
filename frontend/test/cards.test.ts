import { describe, expect, it, vi } from "vitest";
import { groupTargets } from "../src/cards/group";
import { candidates, isOpen, restoreCalls, snapshot, type WallViewHome } from "../src/cards/home";
import { hasDetails, tileKind } from "../src/cards/tile";
import "../src/index";
import { generateDashboard } from "../src/strategy";
import { fakeHass } from "./fake-hass";

const hass = fakeHass({
  areas: [],
  devices: [{ id: "panel", manufacturer: "WallView" }],
  entities: [
    { id: "light.ceiling", state: "on", attributes: { brightness: 153, color_mode: "color_temp", color_temp_kelvin: 3500, supported_color_modes: ["color_temp"] } },
    { id: "light.strip", name: "Bath LED strip", state: "off", attributes: { supported_color_modes: ["onoff"] } },
    { id: "light.mirror", state: "off", attributes: { brightness: 255, color_mode: "brightness" } },
    { id: "light.rgb", state: "on", attributes: { brightness: 90, color_mode: "hs", hs_color: [30, 80], color_temp_kelvin: 2700 } },
    { id: "light.group", state: "on", attributes: { entity_id: ["light.ceiling", "light.rgb"] } },
    { id: "light.display", device: "panel", state: "on" },
    { id: "cover.garage", state: "open", attributes: { device_class: "garage" } },
    { id: "cover.blinds", state: "open", attributes: { device_class: "blind" } },
    { id: "binary_sensor.window", state: "on", attributes: { device_class: "window" } },
    { id: "binary_sensor.motion", state: "on", attributes: { device_class: "motion" } },
    { id: "lock.front", state: "unlocked" },
    { id: "media_player.tv", state: "playing" },
    { id: "climate.floor", state: "heat" },
    { id: "scene.evening", state: "2026-12-02T08:00:00Z" },
    { id: "sensor.t", state: "21" },
  ],
});

describe("tile kinds", () => {
  it("follows the tile rule", () => {
    const kind = (id: string) => tileKind(hass.states[id]);
    expect(["light.ceiling", "cover.blinds", "cover.garage", "media_player.tv", "climate.floor", "lock.front", "scene.evening", "sensor.t"].map(kind)).toEqual([
      "toggle",
      "blinds",
      "door",
      "media",
      "climate",
      "lock",
      "run",
      "readonly",
    ]);
  });

  it("shows details only where there are some", () => {
    expect(hasDetails(hass.states["light.ceiling"])).toBe(true);
    expect(hasDetails(hass.states["light.strip"])).toBe(false);
    expect(hasDetails(hass.states["media_player.tv"])).toBe(true);
  });
});

describe("group toggle", () => {
  it("turns off what is on, else turns on what is not a strip", () => {
    expect(groupTargets(hass, ["light.ceiling", "light.strip", "light.mirror"])).toEqual({ service: "turn_off", targets: ["light.ceiling"] });
    expect(groupTargets(hass, ["light.strip", "light.mirror"])).toEqual({ service: "turn_on", targets: ["light.mirror"] });
    expect(groupTargets(hass, ["light.strip"])).toEqual({ service: "turn_on", targets: ["light.strip"] });
  });
});

describe("home aggregates and undo", () => {
  it("limits Turn off and Undo to lights still shown in the generated rooms", async () => {
    const source = fakeHass({
      areas: [["hall", "Hall"], ["private", "Private"]],
      devices: [{ id: "fixture", area: "private" }],
      entities: [
        { id: "light.lamp", area: "hall", device: "fixture", state: "on" },
        { id: "light.ceiling", area: "hall", state: "on" },
        { id: "light.desk", area: "hall", state: "on" },
        { id: "light.hidden", device: "fixture", state: "on" },
        { id: "light.unassigned", state: "on" },
        { id: "light.group", area: "hall", state: "on", attributes: { entity_id: ["light.hidden"] } },
      ],
    });
    const call = vi.fn(source.callService);
    source.callService = call;
    const card = document.createElement("wallview-home") as WallViewHome;
    card.setConfig(generateDashboard({ hidden_areas: ["private"] }, source).views[0].cards[0]);
    card.hass = source;
    const tap = (action: string) => {
      const button = card.shadowRoot!.querySelector(`[data-press=${action}]`)!;
      for (const type of ["pointerdown", "pointerup"])
        button.dispatchEvent(new PointerEvent(type, { isPrimary: true, bubbles: true, composed: true }));
    };
    vi.useFakeTimers();
    try {
      document.body.append(card);
      await card.updateComplete;
      expect(card.shadowRoot!.querySelector(".num")!.textContent).toBe("3");
      source.entities["light.desk"].area_id = "private";
      tap("off");
      expect(call).toHaveBeenCalledWith("light", "turn_off", {}, { entity_id: ["light.lamp", "light.ceiling"] });
      source.entities["light.ceiling"].area_id = "private";
      vi.advanceTimersByTime(700);
      await card.updateComplete;
      tap("undo");
      expect(call).toHaveBeenLastCalledWith("light", "turn_on", {}, { entity_id: ["light.lamp"] });
      expect(call).toHaveBeenCalledTimes(2);
    } finally {
      card.remove();
      vi.useRealTimers();
    }
  });

  it("counts real lights and open things, never groups or panel devices", () => {
    const c = candidates(hass);
    expect(c.lights).toEqual(["light.ceiling", "light.strip", "light.mirror", "light.rgb"]);
    expect(c.open).toEqual(["cover.garage", "binary_sensor.window", "lock.front"]);
    expect(c.open.filter((id) => isOpen(hass.states[id]))).toHaveLength(3);
  });

  it("restores only the colour attribute of the light's colour mode, batched", () => {
    const shot = snapshot(hass, ["light.ceiling", "light.rgb", "light.mirror"]);
    expect(shot).toEqual([
      { entity_id: "light.ceiling", data: { brightness: 153, color_temp_kelvin: 3500 } },
      { entity_id: "light.rgb", data: { brightness: 90, hs_color: [30, 80] } },
      { entity_id: "light.mirror", data: { brightness: 255 } },
    ]);
    const twins = restoreCalls([...shot, { entity_id: "light.other", data: { brightness: 255 } }]);
    expect(twins.find((c) => c.entity_id.includes("light.mirror"))?.entity_id).toEqual(["light.mirror", "light.other"]);
  });

  it("restores a light in white mode with white and its brightness", () => {
    const white = { ...hass, states: { ...hass.states, "light.white": { entity_id: "light.white", state: "on", attributes: { color_mode: "white", brightness: 120 }, last_changed: "", last_updated: "" } } };
    expect(snapshot(white, ["light.white"])).toEqual([{ entity_id: "light.white", data: { white: 120 } }]);
  });
});
