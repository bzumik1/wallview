import { domainOf, type HassEntity, type HomeAssistant } from "../hass";
import { languageOf, t } from "../i18n";
import { tileKind } from "../cards/tile";
import { supportsColour } from "./colour";

interface BulkAction {
  key: string;
  label: string;
  ids: string[];
  service: string;
  data: Record<string, unknown>;
  hue?: number;
}

export interface BulkRange {
  ids: string[];
  values: number[];
  field: string;
  service: string;
  unit: string;
  label: string;
  current?: number;
  low?: number;
  high?: number;
  signature: string;
}

const supports = (features: unknown, bit: number) => typeof features === "number" && Number.isInteger(features) && features > 0 && !!(features & bit);

export function bulkActions(hass: HomeAssistant, entities: readonly string[], pending: Map<string, { state: string }>) {
  const lang = languageOf(hass.locale?.language);
  const local = (en: string, cs: string, fr: string, es: string) => lang === "cs" ? cs : lang === "fr" ? fr : lang === "es" ? es : en;
  const domain = domainOf(entities[0] ?? "");
  const ids = [...new Set(entities)].filter(id => {
    const s = hass.states[id];
    return s && s.entity_id === id && domainOf(id) === domain && s.state !== "unavailable" && s.state !== "unknown";
  });
  const targets = (test: (s: HassEntity) => boolean) => ids.filter(id => test(hass.states[id]));
  const rows: BulkAction[][] = [];
  const row = (...buttons: BulkAction[]) => {
    const live = buttons.filter(b => b.ids.length);
    if (live.length) rows.push(live);
  };
  const mixed = local("Mixed", "Různé", "Mixte", "Variado");
  const drag = local("Drag the grip ↕ · 100% is fully open", "Táhni za úchyt ↕ · 100 % je úplně otevřeno", "Glisser la barre ↕ · 100 % ouvert", "Arrastra la barra ↕ · 100 % es abierto del todo");
  let note: string | undefined;
  let range: BulkRange | undefined;
  const scale = (ids: string[], field: string, service: string, label: string, read: (s: HassEntity) => unknown,
    presets: number[], values = Array.from({ length: 101 }, (_, i) => i), unit = "%") => {
    if (!ids.length || !values.length) return;
    const readings = ids.map(id => read(hass.states[id]));
    const value = readings[0];
    const current = typeof value === "number" && values.includes(value) && readings.every(v => v === value) ? value : undefined;
    const split = field === "position" && readings.every((v): v is number => typeof v === "number" && v >= 0 && v <= 100);
    if (values.length === 1) presets = values;
    else range = { ids, field, service, label, values, unit, current,
      low: split ? Math.min(...readings) : undefined, high: split ? Math.max(...readings) : undefined,
      signature: [field, ids, unit, values].join("|") };
    row(...presets.filter(v => values.includes(v)).map(v => ({
      key: field.split("_")[0] + ":" + v, label: v + unit, ids, service, data: { [field]: v },
    })));
  };
  if (domain === "light") {
    const lights = targets(s => s.state === "on" || s.state === "off");
    const power = (state: string) => lights.filter(id => (pending.get(id)?.state ?? hass.states[id].state) !== state);
    row(
      { key: "all-on", label: local("Turn on", "Rozsvítit", "Allumer", "Encender"), ids: power("on"), service: "turn_on", data: {} },
      { key: "all-off", label: t(lang, "turn_off"), ids: power("off"), service: "turn_off", data: {} },
    );
    const dim = lights.filter(id => {
      const modes = hass.states[id].attributes.supported_color_modes;
      return Array.isArray(modes) && modes.some(m => ["brightness", "color_temp", "white", "hs", "xy", "rgb", "rgbw", "rgbww"].includes(m));
    });
    scale(dim, "brightness_pct", "turn_on", t(lang, "brightness"), s =>
      s.state === "off" ? 0 : typeof s.attributes.brightness === "number" ? Math.round(s.attributes.brightness * 100 / 255) : undefined, [25, 50, 75, 100]);
    const colour = dim.filter(id => supportsColour(hass, hass.states[id]));
    row(...[0, 40, 125, 210, 280].map((hue, i) => ({
      key: "colour:" + hue, label: local("Red Orange Green Blue Purple", "Červená Oranžová Zelená Modrá Fialová", "Rouge Orange Vert Bleu Violet", "Rojo Naranja Verde Azul Morado").split(" ")[i],
      ids: colour, service: "turn_on", data: { hs_color: [hue, 100] }, hue,
    })));
  } else if (domain === "cover") {
    const covers = (feature: number) => targets(s => tileKind(s) === "blinds" && !s.attributes.entity_id && supports(s.attributes.supported_features, feature));
    scale(covers(4), "position", "set_cover_position", local("Position", "Poloha", "Position", "Posición"), s => s.attributes.current_position, [100, 50, 0]);
    row({ key: "stop", label: local("Stop", "Stop", "Arrêt", "Parar"), ids: covers(8), service: "stop_cover", data: {} });
  } else if (domain === "climate") {
    const unit = hass.config.unit_system?.temperature ?? "°C";
    const f = unit === "°F";
    const grids = targets(({ state, attributes: a }) => state !== "off" && Number.isFinite(a.temperature)
      && (a.supported_features === undefined || supports(a.supported_features, 1))).flatMap(id => {
      const { min_temp: min = f ? 45 : 7, max_temp: max = f ? 95 : 35, target_temp_step: step = f ? 1 : .5, temperature_unit } = hass.states[id].attributes;
      return typeof min === "number" && typeof max === "number" && typeof step === "number"
        && [min, max, step].every(Number.isFinite) && min <= max && step > 0 && (temperature_unit === undefined || temperature_unit === unit)
        ? [{ id, min, max, step }] : [];
    });
    if (grids.length && (f || unit === "°C")) {
      const { min, step } = grids.reduce((a, b) => a.step > b.step ? a : b);
      const max = Math.min(...grids.map(g => g.max));
      const count = Math.floor((max - min) / step + 1e-6) + 1;
      const values = [];
      if (count <= 4096) for (let i = 0; i < count; i++) {
        const v = +(min + i * step).toFixed(6);
        if (grids.every(g => v >= g.min && v <= g.max && Number.isInteger(+((v - g.min) / g.step).toFixed(6)))) values.push(v);
      }
      if (!values.length) note = local("No shared setpoint", "Bez společné teploty", "Aucune consigne commune", "Sin consigna común");
      scale(grids.map(g => g.id), "temperature", "set_temperature", t(lang, "target"), s => s.attributes.temperature,
        f ? [64, 68, 72, 76] : [18, 20, 22, 24], values, unit);
    }
  }
  return { rows, range, mixed, drag, note };
}
