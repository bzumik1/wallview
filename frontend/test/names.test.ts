import { describe, expect, it } from "vitest";
import { lightsOn } from "../src/i18n";
import { entityName, isStrip, stripArea } from "../src/names";
import { fakeHass } from "./fake-hass";

describe("names", () => {
  it("strips the area name from the start", () => {
    expect(stripArea("Bathroom LED strip", "Bathroom")).toBe("LED strip");
    expect(stripArea("Koupelna - zrcadlo", "Koupelna")).toBe("Zrcadlo");
    expect(stripArea("Bathroom", "Bathroom")).toBe("Bathroom");
    expect(stripArea("Bathtub light", "Bath")).toBe("Bathtub light");
    expect(stripArea("Ceiling", undefined)).toBe("Ceiling");
  });

  it("prefers Home Assistant's own entity name", () => {
    const hass = fakeHass({ areas: [], entities: [{ id: "light.a", name: "Bathroom mirror" }] });
    expect(entityName(hass, hass.states["light.a"], "Bathroom")).toBe("Mirror");
    hass.formatEntityName = () => "Kitchen island";
    expect(entityName(hass, hass.states["light.a"], "Kitchen")).toBe("Island");
  });

  it("recognises LED strips by name or icon", () => {
    const hass = fakeHass({
      areas: [],
      entities: [
        { id: "light.bath_led_strip", name: "Bath LED strip" },
        { id: "light.pasek", name: "Pásek vana" },
        { id: "light.ceiling", name: "Ceiling" },
        { id: "light.ledge", name: "Ledge" },
        { id: "light.custom", name: "Kitchen", icon: "mdi:led-strip-variant" },
      ],
    });
    expect(isStrip(hass, "light.bath_led_strip")).toBe(true);
    expect(isStrip(hass, "light.pasek")).toBe(true);
    expect(isStrip(hass, "light.ceiling")).toBe(false);
    expect(isStrip(hass, "light.ledge")).toBe(false);
    expect(isStrip(hass, "light.custom")).toBe(true);
  });

  it("uses Czech plurals", () => {
    expect([1, 2, 5].map((n) => lightsOn("cs", n))).toEqual(["světlo svítí", "světla svítí", "světel svítí"]);
    expect([1, 3].map((n) => lightsOn("en", n))).toEqual(["light on", "lights on"]);
  });
});
