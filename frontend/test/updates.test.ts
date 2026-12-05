import { describe, expect, it } from "vitest";
import { atRest, FORCE_AFTER_MS, reloadReason, guardKey, withoutReadyHash, type Activity } from "../src/rest";
import { FormatCache, UpdateIndex, registriesChanged } from "../src/updates";
import { fakeHass } from "./fake-hass";

const card = (...ids: string[]) => ({ entities: () => ids, receive: () => undefined });

const next = (hass: ReturnType<typeof fakeHass>, id: string, state: string) => ({
  ...hass,
  states: { ...hass.states, [id]: { ...hass.states[id], state } },
});

describe("UpdateIndex", () => {
  const hass = fakeHass({ areas: [], entities: [{ id: "light.a" }, { id: "light.b" }, { id: "sensor.c" }] });

  it("hands hass only to cards whose entities changed", () => {
    const index = new UpdateIndex<ReturnType<typeof card>>();
    const a = card("light.a");
    const b = card("light.b", "sensor.c");
    index.watch(a);
    index.watch(b);
    expect(index.changed(undefined, hass)).toEqual(new Set([a, b]));
    expect(index.changed(hass, next(hass, "sensor.c", "5"))).toEqual(new Set([b]));
    expect(index.changed(hass, { ...hass })).toEqual(new Set());
  });

  it("updates every card when the language, connection or formatters change", () => {
    const index = new UpdateIndex<ReturnType<typeof card>>();
    const a = card("light.a");
    index.watch(a);
    expect(index.changed(hass, { ...hass, connected: false })).toEqual(new Set([a]));
    expect(index.changed(hass, { ...hass, localize: () => "" })).toEqual(new Set([a]));
    expect(index.changed(hass, { ...hass, formatEntityState: () => "" })).toEqual(new Set([a]));
  });

  it("forgets unwatched cards and notices registry changes", () => {
    const index = new UpdateIndex<ReturnType<typeof card>>();
    const a = card("light.a");
    index.watch(a);
    index.unwatch(a);
    expect(index.size).toBe(0);
    expect(index.changed(hass, next(hass, "light.a", "on"))).toEqual(new Set());
    expect(registriesChanged(hass, { ...hass, entities: { ...hass.entities } })).toBe(true);
    expect(registriesChanged(hass, { ...hass })).toBe(false);
  });
});

describe("FormatCache", () => {
  it("caches per state object and clears when Home Assistant's formatter changes", () => {
    const hass = fakeHass({ areas: [], entities: [{ id: "light.a", state: "on" }] });
    let calls = 0;
    hass.formatEntityState = (s) => `${++calls}:${s.state}`;
    const cache = new FormatCache();
    expect(cache.state(hass, "light.a")).toBe("1:on");
    expect(cache.state(hass, "light.a")).toBe("1:on");
    const changed = { ...hass, formatEntityState: (s: { state: string }) => `cs:${s.state}` };
    expect(cache.state(changed, "light.a")).toBe("cs:on");
  });
});

describe("rest and reload rules", () => {
  const base: Activity = { now: 100_000, lastTouch: 0, pointerDown: false, overlayOpen: false, intercomOpen: false, pendingCommands: 0, displayOff: false, waitingSince: 90_000 };

  it("waits for 30 s without touch, no overlay and no pending command", () => {
    expect(atRest(base)).toBe(true);
    expect(atRest({ ...base, lastTouch: 80_000 })).toBe(false);
    expect(atRest({ ...base, overlayOpen: true })).toBe(false);
    expect(atRest({ ...base, pendingCommands: 1 })).toBe(false);
    expect(atRest({ ...base, lastTouch: 99_000, displayOff: true })).toBe(true);
  });

  it("forces after 30 min but never under a finger or during the intercom", () => {
    const forced = { ...base, lastTouch: base.now, overlayOpen: true, waitingSince: base.now - FORCE_AFTER_MS };
    expect(atRest(forced)).toBe(true);
    expect(atRest({ ...forced, pointerDown: true })).toBe(false);
    expect(atRest({ ...forced, intercomOpen: true })).toBe(false);
  });

  it("reloads after an update and once for a stale bundle", () => {
    expect(reloadReason({ builtIn: "1", atLoad: "1", current: "2", guard: null })).toBe("updated");
    expect(reloadReason({ builtIn: "1", atLoad: "1", current: "1", guard: null })).toBeUndefined();
    expect(reloadReason({ builtIn: "1", atLoad: "2", current: "2", guard: null })).toBe("stale-bundle");
    expect(reloadReason({ builtIn: "1", atLoad: "2", current: "2", guard: guardKey("1", "2") })).toBeUndefined();
  });

  it("removes the ready marker from URLs", () => {
    expect(withoutReadyHash("/wallview?panel=x#wallview-ready")).toBe("/wallview?panel=x");
    expect(withoutReadyHash("/wallview")).toBe("/wallview");
  });
});
