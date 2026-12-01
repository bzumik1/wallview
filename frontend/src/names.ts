import type { HassEntity, HomeAssistant } from "./hass";

const STRIP_WORDS = ["led", "strip", "pásek", "pasek", "stripe"];

export const baseName = (hass: HomeAssistant, stateObj: HassEntity): string => {
  const formatted = hass.formatEntityName?.(stateObj, { type: "entity" });
  if (formatted) return formatted;
  return hass.entities[stateObj.entity_id]?.name || stateObj.attributes.friendly_name || stateObj.entity_id;
};

export const stripArea = (name: string, areaName: string | undefined): string => {
  if (!areaName) return name;
  const prefix = areaName.toLocaleLowerCase();
  const lower = name.toLocaleLowerCase();
  if (!lower.startsWith(prefix)) return name;
  if (/[\p{L}\p{N}]/u.test(name.charAt(areaName.length))) return name;
  const rest = name.slice(areaName.length).replace(/^[\s\-–:·,]+/, "");
  if (!rest || rest.length === name.length) return name;
  return rest.charAt(0).toLocaleUpperCase() + rest.slice(1);
};

export const entityName = (hass: HomeAssistant, stateObj: HassEntity, areaName?: string): string => stripArea(baseName(hass, stateObj), areaName);

export const isStrip = (hass: HomeAssistant, entityId: string): boolean => {
  const icon = hass.entities[entityId]?.icon ?? hass.states[entityId]?.attributes.icon ?? "";
  if (icon.includes("led-strip")) return true;
  const stateObj = hass.states[entityId];
  const name = `${entityId} ${stateObj ? baseName(hass, stateObj) : ""}`.toLocaleLowerCase();
  return STRIP_WORDS.some((word) => new RegExp(`(^|[^\\p{L}])${word}([^\\p{L}]|$)`, "u").test(name));
};
