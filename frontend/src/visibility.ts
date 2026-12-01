import type { HomeAssistant } from "./hass";

export type Condition = Record<string, unknown>;

const WEEKDAYS = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const warned = new Set<string>();

const list = (value: unknown): string[] | undefined => {
  if (value === undefined || value === null) return undefined;
  return (Array.isArray(value) ? value : [value]).map(String);
};

const entityOf = (c: Condition): string | undefined => {
  const id = c.entity_id ?? c.entity;
  return typeof id === "string" ? id : undefined;
};

const valueOf = (hass: HomeAssistant, c: Condition): string | undefined => {
  const id = entityOf(c);
  const stateObj = id ? hass.states[id] : undefined;
  if (!stateObj) return undefined;
  if (typeof c.attribute === "string") {
    const attr = stateObj.attributes[c.attribute];
    return attr === undefined || attr === null ? undefined : String(attr);
  }
  return stateObj.state;
};

const resolve = (hass: HomeAssistant, value: string): string => hass.states[value]?.state ?? value;

const stateCondition = (hass: HomeAssistant, c: Condition): boolean => {
  const value = valueOf(hass, c);
  if (value === undefined) return false;
  const wanted = list(c.state)?.map((s) => resolve(hass, s));
  const unwanted = list(c.state_not)?.map((s) => resolve(hass, s));
  if (wanted && !wanted.includes(value)) return false;
  if (unwanted && unwanted.includes(value)) return false;
  return !!(wanted || unwanted);
};

const bound = (hass: HomeAssistant, value: unknown): number | undefined => {
  if (value === undefined || value === null) return undefined;
  const n = typeof value === "number" ? value : Number(hass.states[String(value)]?.state ?? value);
  return Number.isFinite(n) ? n : Number.NaN;
};

const numericCondition = (hass: HomeAssistant, c: Condition): boolean => {
  const value = Number(valueOf(hass, c));
  if (!Number.isFinite(value)) return false;
  const above = bound(hass, c.above);
  const below = bound(hass, c.below);
  if (above === undefined && below === undefined) return false;
  if (above !== undefined && !(value > above)) return false;
  if (below !== undefined && !(value < below)) return false;
  return true;
};

const minutes = (hhmm: unknown): number | undefined => {
  const match = /^(\d{1,2}):(\d{2})/.exec(String(hhmm ?? ""));
  return match ? Number(match[1]) * 60 + Number(match[2]) : undefined;
};

const timeCondition = (c: Condition, now: Date): boolean => {
  const current = now.getHours() * 60 + now.getMinutes();
  const after = minutes(c.after);
  const before = minutes(c.before);
  const days = list(c.weekdays);
  if (days?.length && !days.includes(WEEKDAYS[now.getDay()])) return false;
  if (after !== undefined && before !== undefined && after > before) return current >= after || current < before;
  if (after !== undefined && current < after) return false;
  if (before !== undefined && current >= before) return false;
  return after !== undefined || before !== undefined || !!days?.length;
};

const locationCondition = (hass: HomeAssistant, c: Condition): boolean | undefined => {
  const locations = list(c.locations);
  if (!locations || c.target !== undefined || c.match_mode !== undefined) return undefined;
  const person = Object.values(hass.states).find((s) => s.entity_id.startsWith("person.") && s.attributes.user_id === hass.user?.id);
  return !!person && locations.includes(person.state);
};

const unknown = (c: Condition): boolean => {
  const key = JSON.stringify(c);
  if (!warned.has(key)) {
    warned.add(key);
    console.warn("WallView: visibility condition not supported on the panel, card hidden", c);
  }
  return false;
};

export const visible = (hass: HomeAssistant, conditions: unknown, now = new Date()): boolean => {
  const items: unknown[] = Array.isArray(conditions) ? conditions : conditions ? [conditions] : [];
  return items.every((c) => check(hass, c as Condition, now));
};

export const check = (hass: HomeAssistant, c: Condition, now = new Date()): boolean => {
  if (!c || typeof c !== "object") return unknown({ value: c });
  if (c.enabled === false) return true;
  if (!("condition" in c)) return stateCondition(hass, c);
  const children = Array.isArray(c.conditions) ? (c.conditions as Condition[]) : [];
  switch (c.condition) {
    case "state":
      return stateCondition(hass, c);
    case "numeric_state":
      return numericCondition(hass, c);
    case "screen":
      return typeof c.media_query === "string" && !!c.media_query && matchMedia(c.media_query).matches;
    case "user":
      return !!hass.user && (list(c.users) ?? []).includes(hass.user.id);
    case "time":
      return timeCondition(c, now);
    case "location":
      return locationCondition(hass, c) ?? unknown(c);
    case "and":
      return children.every((child) => check(hass, child, now));
    case "or":
      return children.some((child) => check(hass, child, now));
    case "not":
      return !children.some((child) => check(hass, child, now));
    default:
      return unknown(c);
  }
};

export const conditionEntities = (conditions: unknown): string[] => {
  const ids = new Set<string>();
  const walk = (c: unknown): void => {
    if (!c || typeof c !== "object") return;
    if (Array.isArray(c)) return c.forEach(walk);
    const condition = c as Condition;
    const id = entityOf(condition);
    if (id) ids.add(id);
    for (const key of ["above", "below"]) if (typeof condition[key] === "string" && String(condition[key]).includes(".")) ids.add(String(condition[key]));
    for (const value of list(condition.state) ?? []) if (/^[a-z_]+\.[a-z0-9_]+$/.test(value)) ids.add(value);
    walk(condition.conditions);
  };
  walk(conditions);
  return [...ids];
};
