import { afterEach, describe, expect, it, vi } from "vitest";
import { generateDashboard } from "../src/strategy";
import { fakeHass, type FakeEntity } from "./fake-hass";

const light = (id: string, area: string, extra: Partial<FakeEntity> = {}): FakeEntity => ({ id: `light.${id}`, area, name: id, ...extra });

const home = () =>
  fakeHass({
    areas: [
      ["living_room", "Living room"],
      ["bathroom", "Bathroom"],
      ["kitchen", "Kitchen"],
      ["attic", "Attic"],
    ],
    devices: [
      { id: "panel", area: "living_room", manufacturer: "WallView" },
      { id: "thermostat", area: "living_room", manufacturer: "Acme" },
    ],
    entities: [
      light("ceiling", "living_room"),
      light("floor_lamp", "living_room"),
      { id: "cover.blinds", area: "living_room", name: "Blinds", attributes: { device_class: "blind" } },
      { id: "media_player.tv", area: "living_room", name: "TV" },
      { id: "climate.living_room", device: "thermostat", name: "Thermostat" },
      { id: "sensor.living_temperature", device: "thermostat", attributes: { device_class: "temperature" } },
      { id: "light.display", device: "panel", name: "Display" },
      { id: "switch.restart", area: "living_room", category: "config" },
      { id: "switch.hidden_plug", area: "living_room", hidden: true },
      light("bath_led_strip", "bathroom"),
      light("ceiling_bath", "bathroom"),
      light("mirror", "bathroom"),
      light("shower", "bathroom"),
      light("night", "bathroom"),
      { id: "climate.floor", area: "bathroom" },
      { id: "fan.bathroom", area: "bathroom" },
      { id: "sensor.bath_humidity", area: "bathroom", attributes: { device_class: "humidity" } },
      { id: "sensor.kitchen_power", area: "kitchen", attributes: { device_class: "power" } },
      { id: "lock.front_door", area: "living_room" },
      { id: "weather.home" },
      { id: "scene.evening" },
      { id: "scene.movie", area: "living_room" },
    ],
  });

describe("generateDashboard", () => {
  it("starts with Home and skips areas with nothing to control", () => {
    const config = generateDashboard({}, home());
    expect(config.views.map((v) => v.path)).toEqual(["home", "living_room", "living_room-2", "bathroom"]);
    const { light_areas, ...card } = config.views[0].cards[0];
    expect(card).toEqual({ type: "custom:wallview-home", weather: "weather.home", scenes: ["scene.evening"] });
    expect(light_areas).toEqual({
      "light.ceiling": "living_room",
      "light.floor_lamp": "living_room",
      "light.bath_led_strip": "bathroom",
      "light.ceiling_bath": "bathroom",
      "light.mirror": "bathroom",
      "light.shower": "bathroom",
      "light.night": "bathroom",
    });
  });

  it("leaves out hidden, categorised, panel and lock entities by default", () => {
    const living = generateDashboard({}, home()).views[1];
    const entities = living.cards.flatMap((c) => (c.entity ? [c.entity] : ((c.entities as string[]) ?? [])));
    expect(entities).not.toContain("switch.restart");
    expect(entities).not.toContain("switch.hidden_plug");
    expect(entities).not.toContain("light.display");
    expect(entities).not.toContain("lock.front_door");
    expect(living.temperature).toBe("sensor.living_temperature");
  });

  it("keeps the main light and groups the others when a room overflows", () => {
    const bathroom = generateDashboard({}, home()).views.find((v) => v.path === "bathroom")!;
    expect(bathroom.cards).toEqual([
      { type: "custom:wallview-tile", entity: "light.ceiling_bath" },
      { type: "custom:wallview-group", kind: "other_lights", entities: ["light.bath_led_strip", "light.mirror", "light.shower", "light.night"] },
      { type: "custom:wallview-tile", entity: "climate.floor" },
      { type: "custom:wallview-tile", entity: "fan.bathroom" },
    ]);
    expect(bathroom.humidity).toBe("sensor.bath_humidity");
  });

  it("splits a room into pages when grouping is not enough", () => {
    const config = generateDashboard({}, home());
    const living = config.views.filter((v) => v.area === "living_room");
    expect(living.map((v) => v.path)).toEqual(["living_room", "living_room-2"]);
    expect(living[0].cards).toHaveLength(4);
    expect(living.every((v) => v.title === "Living room")).toBe(true);
  });

  it("puts the panel's own area right after Home and uses its sensors", () => {
    const hass = home();
    const config = generateDashboard({ panel: "panel", rest_page: "panel", area_order: ["bathroom"] }, hass);
    expect(config.views.map((v) => v.area ?? v.path).slice(0, 3)).toEqual(["home", "living_room", "living_room"]);
    expect(config.views[0].cards[0].temperature).toBe("sensor.living_temperature");
    expect(config.wallview).toEqual({ panel: "panel", panel_area: "living_room", rest_page: "panel", return_home_after: 120, hold_scenes: [] });
  });

  it("falls back to Home as rest page without a known panel area", () => {
    expect(generateDashboard({ rest_page: "panel" }, home()).wallview.rest_page).toBe("home");
  });

  it("honours hidden areas and six tiles per page", () => {
    const config = generateDashboard({ hidden_areas: ["bathroom"], tiles_per_page: 6 }, home());
    expect(config.views.map((v) => v.path)).toEqual(["home", "living_room"]);
    expect(config.views[1].cards).toHaveLength(6);
  });

  it("shows locks only when allowed", () => {
    const config = generateDashboard({ allow_locks: true }, home());
    const living = config.views.filter((v) => v.area === "living_room").flatMap((v) => v.cards.map((c) => c.entity));
    expect(living).toContain("lock.front_door");
  });

  it("titles Home in the user's language", () => {
    const hass = home();
    hass.locale = { language: "cs" };
    expect(generateDashboard({}, hass).views[0].title).toBe("Domů");
  });

  it("does not depend on time or call order", () => {
    const hass = home();
    expect(JSON.stringify(generateDashboard({}, hass))).toBe(JSON.stringify(generateDashboard({}, hass)));
  });
});

describe("a tall display", () => {
  const tall = (matches: boolean) => vi.spyOn(window, "matchMedia").mockImplementation((query: string) => ({ matches, media: query }) as MediaQueryList);

  afterEach(() => vi.restoreAllMocks());

  it("gets six tiles per page unless the dashboard says otherwise", () => {
    tall(true);
    const rooms = generateDashboard({}, home()).views.filter((view) => view.area);
    expect(rooms.some((view) => view.tiles === 6)).toBe(true);
    expect(generateDashboard({ tiles_per_page: 4 }, home()).views.some((view) => view.tiles === 6)).toBe(false);
  });

  it("keeps four on a square display", () => {
    tall(false);
    expect(generateDashboard({}, home()).views.some((view) => view.tiles === 6)).toBe(false);
  });
});
