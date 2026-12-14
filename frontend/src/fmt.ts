import type { HomeAssistant } from "./hass";

const numbers = new Map<string, Intl.NumberFormat>();
const dates = new Map<string, Intl.DateTimeFormat>();

export const numberFormat = (language: string | undefined, options: Intl.NumberFormatOptions = {}): Intl.NumberFormat => {
  const key = `${language}|${JSON.stringify(options)}`;
  let format = numbers.get(key);
  if (!format) numbers.set(key, (format = new Intl.NumberFormat(language || "en", options)));
  return format;
};

export const dateFormat = (language: string | undefined, options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat => {
  const key = `${language}|${JSON.stringify(options)}`;
  let format = dates.get(key);
  if (!format) dates.set(key, (format = new Intl.DateTimeFormat(language || "en", options)));
  return format;
};

const hour12 = (hass: HomeAssistant): boolean | undefined => {
  const mode = hass.locale?.time_format;
  if (mode === "12") return true;
  if (mode === "24") return false;
  return undefined;
};

let wallZone = false;

export const useHomeTimeZone = (on: boolean): void => {
  wallZone = on;
};

const timeZone = (hass: HomeAssistant): string | undefined => (wallZone || hass.locale?.time_zone === "server" ? hass.config?.time_zone || undefined : undefined);

const timeFormat = (hass: HomeAssistant): Intl.DateTimeFormat => {
  const options: Intl.DateTimeFormatOptions = { hour: "numeric", minute: "2-digit" };
  const h12 = hour12(hass);
  if (h12 !== undefined) options.hour12 = h12;
  const zone = timeZone(hass);
  if (zone) options.timeZone = zone;
  return dateFormat(hass.locale?.language, options);
};

export const formatTime = (hass: HomeAssistant, date = new Date()): string => timeFormat(hass).format(date);

export interface TimeParts {
  time: string;
  period: string;
  periodFirst: boolean;
}

export const formatTimeParts = (hass: HomeAssistant, date = new Date()): TimeParts => {
  const parts = timeFormat(hass).formatToParts(date);
  const hour = parts.findIndex((part) => part.type === "hour");
  const minute = parts.findIndex((part) => part.type === "minute");
  const period = parts.findIndex((part) => part.type === "dayPeriod");
  if (hour < 0 || minute < hour || period < 0) return { time: parts.map((part) => part.value).join(""), period: "", periodFirst: false };
  const time = parts.slice(hour, minute + 1).map((part) => part.value).join("");
  return { time, period: parts[period].value, periodFirst: period < hour };
};

export const formatDate = (hass: HomeAssistant, date = new Date()): string => {
  const options: Intl.DateTimeFormatOptions = { weekday: "long", day: "numeric", month: "long" };
  const zone = timeZone(hass);
  if (zone) options.timeZone = zone;
  return dateFormat(hass.locale?.language, options).format(date);
};

export const localNow = (hass: HomeAssistant, date = new Date()): { minutes: number; weekday: number } => {
  const zone = timeZone(hass);
  if (!zone) return { minutes: date.getHours() * 60 + date.getMinutes(), weekday: date.getDay() };
  const parts = dateFormat("en-US", { timeZone: zone, hour: "numeric", minute: "numeric", weekday: "short", hourCycle: "h23" }).formatToParts(date);
  const get = (type: string) => parts.find((p) => p.type === type)?.value ?? "";
  return { minutes: Number(get("hour")) * 60 + Number(get("minute")), weekday: ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"].indexOf(get("weekday")) };
};

export const percent = (hass: HomeAssistant, value: number): string => `${numberFormat(hass.locale?.language, { maximumFractionDigits: 0 }).format(value)}\u00a0%`;

export const degrees = (hass: HomeAssistant, value: number, minimumFractionDigits: number): string =>
  `${numberFormat(hass.locale?.language, { minimumFractionDigits, maximumFractionDigits: 1 }).format(value)}°`;
