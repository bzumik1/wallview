import { describe, expect, it } from "vitest";
import { formatTimeParts } from "../src/fmt";
import type { HomeAssistant } from "../src/hass";
import { fakeHass } from "./fake-hass";

const morning = new Date("2026-12-04T09:05:00Z");

const hass = (language: string, time_format: string): HomeAssistant => {
  const h = fakeHass({ areas: [], entities: [], language });
  h.locale = { language, time_format, time_zone: "server" };
  h.config = { time_zone: "UTC" };
  return h;
};

describe("formatTimeParts", () => {
  it("splits the day period off a 12-hour time", () => {
    expect(formatTimeParts(hass("en", "12"), morning)).toEqual({ time: "9:05", period: "AM", periodFirst: false });
  });

  it("keeps the day period in front where the language puts it there", () => {
    expect(formatTimeParts(hass("ko", "12"), morning)).toEqual({ time: "9:05", period: "오전", periodFirst: true });
    expect(formatTimeParts(hass("zh", "12"), morning)).toEqual({ time: "9:05", period: "上午", periodFirst: true });
  });

  it("has no day period in a 24-hour time", () => {
    expect(formatTimeParts(hass("en", "24"), morning)).toEqual({ time: "09:05", period: "", periodFirst: false });
    expect(formatTimeParts(hass("cs", "24"), morning)).toEqual({ time: "9:05", period: "", periodFirst: false });
  });
});

describe("the wall panel's clock", () => {
  it("follows Home Assistant's time zone, not the panel's", async () => {
    const { formatTime, useHomeTimeZone } = await import("../src/fmt");
    const hass = fakeHass({ areas: [], entities: [] });
    hass.locale = { language: "en", time_format: "24", time_zone: "local" };
    hass.config = { time_zone: "Asia/Jerusalem" };
    const noon = new Date("2026-12-13T12:00:00Z");
    useHomeTimeZone(true);
    expect(formatTime(hass, noon)).toBe("14:00");
    useHomeTimeZone(false);
    expect(formatTime(hass, noon)).toBe(new Intl.DateTimeFormat("en", { hour: "numeric", minute: "2-digit", hour12: false }).format(noon));
  });
});
