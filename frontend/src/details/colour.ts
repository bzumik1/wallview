import type { HassEntity, HomeAssistant } from "../hass";

export const HUES: readonly (readonly [number, number, string, string])[] = [
  [0, 58, "Red", "Červená"],
  [25, 58, "Orange", "Oranžová"],
  [42, 58, "Amber", "Jantarová"],
  [55, 58, "Yellow", "Žlutá"],
  [90, 50, "Lime", "Limetková"],
  [125, 50, "Green", "Zelená"],
  [165, 50, "Teal", "Tyrkysová"],
  [190, 50, "Cyan", "Azurová"],
  [225, 58, "Blue", "Modrá"],
  [255, 58, "Indigo", "Indigová"],
  [280, 58, "Purple", "Fialová"],
  [320, 58, "Pink", "Růžová"],
];

export const PASTEL = 50;
export const VIVID = 100;
export const VIVID_FROM = 65;
export const SHOWS_COLOUR = 20;
export const WHITE_MAX = 20;
export const WHITE_EXACT = 2;
export const KEEP_MARK = 10;
export const UNCHANGED_MATCH = 25;

const COLOUR_MODES = new Set(["hs", "xy", "rgb", "rgbw", "rgbww"]);
const NO_EFFECT = new Set(["off", "none", "solid"]);

export const hueDistance = (a: number, b: number): number => {
  const d = Math.abs((((a - b) % 360) + 360) % 360);
  return Math.min(d, 360 - d);
};

export const nearestField = (hue: number): number =>
  HUES.reduce((best, [h], i) => (hueDistance(hue, h) < hueDistance(hue, HUES[best][0]) ? i : best), 0);

export const vivid = (saturation: number): boolean => saturation >= VIVID_FROM;

export const effectName = (s: HassEntity): string | undefined => {
  const effect = s.attributes.effect;
  return typeof effect === "string" && effect && !NO_EFFECT.has(effect.toLowerCase()) ? effect : undefined;
};

export interface Reading {
  on: boolean;
  mode: string;
  colourMode: boolean;
  hue: number;
  saturation: number;
  effect?: string;
  showsColour: boolean;
}

export const read = (s: HassEntity): Reading => {
  const on = s.state === "on";
  const mode = String(s.attributes.color_mode ?? "");
  const hs = Array.isArray(s.attributes.hs_color) ? (s.attributes.hs_color as number[]) : undefined;
  const colourMode = on && COLOUR_MODES.has(mode) && !!hs;
  const effect = on ? effectName(s) : undefined;
  const hue = hs ? Number(hs[0]) : 0;
  const saturation = hs ? Number(hs[1]) : 0;
  return { on, mode, colourMode, hue, saturation, effect, showsColour: colourMode && saturation > SHOWS_COLOUR && !effect };
};

const modesOf = (s: HassEntity | undefined): string[] => (s?.attributes.supported_color_modes as string[] | undefined) ?? [];

const members = (hass: HomeAssistant, s: HassEntity): HassEntity[] | undefined =>
  Array.isArray(s.attributes.entity_id) ? s.attributes.entity_id.map((id) => hass.states[id]).filter((m): m is HassEntity => !!m) : undefined;

export const supportsColour = (hass: HomeAssistant, s: HassEntity): boolean => {
  const group = members(hass, s);
  if (group?.length) return group.every((m) => modesOf(m).some((mode) => COLOUR_MODES.has(mode)));
  return modesOf(s).some((mode) => COLOUR_MODES.has(mode));
};

export const hasWhiteMode = (hass: HomeAssistant, s: HassEntity): boolean => {
  const group = members(hass, s);
  if (group?.length) return group.every((m) => modesOf(m).includes("white"));
  return modesOf(s).includes("white");
};

export const showsWhite = (r: Reading): boolean => r.on && !r.effect && (r.mode === "white" || (r.colourMode && r.saturation <= WHITE_MAX));

export const fieldColour = (field: number, pastel: boolean): string => {
  const [h, l] = HUES[field];
  return pastel ? `hsl(${h} 70% 80%)` : `hsl(${h} 90% ${l}%)`;
};
