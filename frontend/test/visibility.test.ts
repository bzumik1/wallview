import { describe, expect, it, vi } from "vitest";
import { check, conditionEntities, visible } from "../src/visibility";
import { fakeHass } from "./fake-hass";

const hass = fakeHass({
  areas: [],
  entities: [
    { id: "light.a", state: "on", attributes: { brightness: 200 } },
    { id: "sensor.t", state: "21.5" },
    { id: "input_number.limit", state: "20" },
    { id: "person.kiosk", state: "home", attributes: { user_id: "u1" } },
  ],
});
hass.user = { id: "u1", is_admin: false, name: "WallView" };

describe("visibility", () => {
  it("accepts the legacy form without a condition key", () => {
    expect(check(hass, { entity: "light.a", state: "on" })).toBe(true);
    expect(check(hass, { entity: "light.a", state_not: "on" })).toBe(false);
  });

  it("evaluates state with lists, attributes and entity references", () => {
    expect(check(hass, { condition: "state", entity: "light.a", state: ["off", "on"] })).toBe(true);
    expect(check(hass, { condition: "state", entity_id: "light.a", attribute: "brightness", state: "200" })).toBe(true);
    expect(check(hass, { condition: "state", entity: "sensor.t", state: "input_number.limit" })).toBe(false);
    expect(check(hass, { condition: "state", entity: "light.missing", state: "on" })).toBe(false);
  });

  it("evaluates numeric_state with numbers and entities", () => {
    expect(check(hass, { condition: "numeric_state", entity: "sensor.t", above: 20, below: 22 })).toBe(true);
    expect(check(hass, { condition: "numeric_state", entity: "sensor.t", above: "input_number.limit" })).toBe(true);
    expect(check(hass, { condition: "numeric_state", entity: "sensor.t", below: 21 })).toBe(false);
  });

  it("evaluates user, time and location for the kiosk user", () => {
    expect(check(hass, { condition: "user", users: ["u1"] })).toBe(true);
    const evening = new Date(2026, 11, 2, 21, 30);
    expect(check(hass, { condition: "time", after: "21:00", before: "06:00" }, evening)).toBe(true);
    expect(check(hass, { condition: "time", after: "08:00", before: "20:00" }, evening)).toBe(false);
    expect(check(hass, { condition: "time", weekdays: ["wed"] }, evening)).toBe(true);
    expect(check(hass, { condition: "location", locations: ["home"] })).toBe(true);
  });

  it("combines with and, or and not", () => {
    const on = { condition: "state", entity: "light.a", state: "on" };
    const off = { condition: "state", entity: "light.a", state: "off" };
    expect(check(hass, { condition: "and", conditions: [on, off] })).toBe(false);
    expect(check(hass, { condition: "or", conditions: [on, off] })).toBe(true);
    expect(check(hass, { condition: "not", conditions: [off] })).toBe(true);
    expect(visible(hass, [on, { condition: "not", conditions: [off] }])).toBe(true);
    expect(visible(hass, undefined)).toBe(true);
  });

  it("hides cards with unknown conditions and warns once", () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    expect(check(hass, { condition: "view_columns", min: 2 })).toBe(false);
    expect(check(hass, { condition: "view_columns", min: 2 })).toBe(false);
    expect(warn).toHaveBeenCalledTimes(1);
    warn.mockRestore();
  });

  it("lists the entities a condition depends on", () => {
    expect(conditionEntities([{ condition: "numeric_state", entity: "sensor.t", above: "input_number.limit" }, { condition: "or", conditions: [{ entity: "light.a", state: "on" }] }])).toEqual(["sensor.t", "input_number.limit", "light.a"]);
  });
});
