import { localNow } from "./fmt";
import type { HomeAssistant } from "./hass";

export type Condition = Record<string, unknown>;

const WEEKDAYS = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const SIMPLE_KEYS = new Set(["condition", "entity", "entity_id", "state", "state_not", "attribute", "above", "below", "enabled"]);
const warned = new Set<string>();

const list = (value: unknown): string[] | undefined => {
  if (value === undefined || value === null) return undefined;
  return (Array.isArray(value) ? value : [value]).map(String);
};

const entityOf = (c: Condition): string | undefined => {
  const id = c.entity_id ?? c.entity;
  return typeof id === "string" ? id : undefined;
};

const valueOf = (hass: HomeAssistant, c: Condition): string => {
  const id = entityOf(c);
  const stateObj = id ? hass.states[id] : undefined;
  if (!stateObj) return "unavailable";
  if (typeof c.attribute === "string") {
    const attr = stateObj.attributes[c.attribute];
    return attr === undefined || attr === null ? "unavailable" : String(attr);
  }
  return stateObj.state;
};

const resolve = (hass: HomeAssistant, value: string): string => hass.states[value]?.state ?? value;

const unknown = (c: Condition): boolean => {
  const key = JSON.stringify(c);
  if (!warned.has(key)) {
    warned.add(key);
    console.warn("WallView: visibility condition not supported on the panel, card hidden", c);
  }
  return false;
};

const stateCondition = (hass: HomeAssistant, c: Condition): boolean => {
  if (Object.keys(c).some((key) => !SIMPLE_KEYS.has(key))) return unknown(c);
  const value = valueOf(hass, c);
  const wanted = list(c.state);
  if (wanted) return wanted.map((s) => resolve(hass, s)).includes(value);
  const unwanted = list(c.state_not);
  if (unwanted) return !unwanted.map((s) => resolve(hass, s)).includes(value);
  return false;
};

const bound = (hass: HomeAssistant, value: unknown): number => {
  if (value === undefined || value === null) return Number.NaN;
  return typeof value === "number" ? value : Number(hass.states[String(value)]?.state ?? value);
};

const numericCondition = (hass: HomeAssistant, c: Condition): boolean => {
  if (Object.keys(c).some((key) => !SIMPLE_KEYS.has(key))) return unknown(c);
  const value = Number(valueOf(hass, c));
  if (!Number.isFinite(value)) return false;
  const above = bound(hass, c.above);
  const below = bound(hass, c.below);
  if (!Number.isNaN(above) && !(value > above)) return false;
  if (!Number.isNaN(below) && !(value < below)) return false;
  return true;
};

const minutes = (hhmm: unknown): number | undefined => {
  const match = /^(\d{1,2}):(\d{2})/.exec(String(hhmm ?? ""));
  return match ? Number(match[1]) * 60 + Number(match[2]) : undefined;
};

const timeCondition = (hass: HomeAssistant, c: Condition, now: Date): boolean => {
  const { minutes: current, weekday } = localNow(hass, now);
  const after = minutes(c.after);
  const before = minutes(c.before);
  const days = list(c.weekdays);
  if (days?.length && !days.includes(WEEKDAYS[weekday])) return false;
  if (after !== undefined && before !== undefined && after > before) return current >= after || current < before;
  if (after !== undefined && current < after) return false;
  if (before !== undefined && current >= before) return false;
  return true;
};

const locationCondition = (hass: HomeAssistant, c: Condition): boolean => {
  if (c.target !== undefined || c.match_mode !== undefined) return unknown(c);
  const person = Object.values(hass.states).find((s) => s.entity_id.startsWith("person.") && s.attributes.user_id === hass.user?.id);
  if (!person) return false;
  if (list(c.locations)?.includes(person.state)) return true;
  return c.away === true && person.state === "not_home";
};

export const check = (hass: HomeAssistant, c: Condition, now = new Date()): boolean => {
  if (!c || typeof c !== "object") return unknown({ value: c });
  if (c.enabled === false) return true;
  if (!("condition" in c)) return stateCondition(hass, { condition: "state", ...c });
  const children = Array.isArray(c.conditions) ? (c.conditions as Condition[]) : undefined;
  const all = () => !children || children.every((child) => check(hass, child, now));
  switch (c.condition) {
    case "state":
      return stateCondition(hass, c);
    case "numeric_state":
      return numericCondition(hass, c);
    case "screen":
      return typeof c.media_query === "string" && !!c.media_query && matchMedia(c.media_query).matches;
    case "user":
      return !!hass.user?.id && (list(c.users) ?? []).includes(hass.user.id);
    case "time":
      return timeCondition(hass, c, now);
    case "location":
      return locationCondition(hass, c);
    case "view_columns":
      return true;
    case "and":
      return all();
    case "or":
      return !children || children.some((child) => check(hass, child, now));
    case "not":
      return !children || !children.every((child) => check(hass, child, now));
    default:
      return unknown(c);
  }
};

export const visible = (hass: HomeAssistant, conditions: unknown, now = new Date()): boolean => {
  const items: unknown[] = Array.isArray(conditions) ? conditions : conditions ? [conditions] : [];
  return items.every((c) => check(hass, c as Condition, now));
};

export interface Dependencies {
  entities: string[];
  timed: boolean;
}

export const dependencies = (conditions: unknown): Dependencies => {
  const ids = new Set<string>();
  let timed = false;
  const walk = (c: unknown): void => {
    if (!c || typeof c !== "object") return;
    if (Array.isArray(c)) return c.forEach(walk);
    const condition = c as Condition;
    if (condition.condition === "time" || condition.condition === "location") timed = true;
    if (condition.condition === "location") ids.add("person.*");
    const id = entityOf(condition);
    if (id) ids.add(id);
    for (const key of ["above", "below"]) if (typeof condition[key] === "string" && String(condition[key]).includes(".")) ids.add(String(condition[key]));
    for (const value of [...(list(condition.state) ?? []), ...(list(condition.state_not) ?? [])]) if (/^[a-z_]+\.[a-z0-9_]+$/.test(value)) ids.add(value);
    walk(condition.conditions);
  };
  walk(conditions);
  ids.delete("person.*");
  return { entities: [...ids], timed };
};
