import { css, html, nothing } from "lit";
import { domainOf, type HassEntity, type HomeAssistant } from "../hass";
import { lightsOn, t } from "../i18n";
import { icon } from "../icons";
import { entityName } from "../names";
import type { CardConfig } from "../strategy";
import { tokens } from "../tokens";
import { WallViewCard } from "./base";

export interface HomeConfig extends CardConfig {
  weather?: string;
  temperature?: string;
  humidity?: string;
  scenes?: string[];
  mode?: string;
}

interface LightSnapshot {
  entity_id: string;
  data: Record<string, unknown>;
}

const AGGREGATE_MS = 500;
const UNDO_MS = 6000;
const UNDO_ARM_MS = 600;
const DONE_MS = 1500;
const OPEN_CLASSES = new Set(["door", "window", "garage_door", "opening"]);
const COLOR_KEYS: Record<string, string> = { color_temp: "color_temp_kelvin", hs: "hs_color", rgb: "rgb_color", rgbw: "rgbw_color", rgbww: "rgbww_color", xy: "xy_color" };

const counted = (hass: HomeAssistant, id: string): boolean => {
  const entry = hass.entities[id];
  if (!entry || entry.hidden || entry.entity_category) return false;
  return !(entry.device_id && hass.devices[entry.device_id]?.manufacturer === "WallView");
};

const areaOf = (hass: HomeAssistant, id: string): string | undefined => {
  const entry = hass.entities[id];
  return entry?.area_id ?? (entry?.device_id ? hass.devices[entry.device_id]?.area_id ?? undefined : undefined);
};

export const lightsOnNow = (hass: HomeAssistant): string[] =>
  Object.keys(hass.states).filter((id) => domainOf(id) === "light" && hass.states[id].state === "on" && counted(hass, id) && !Array.isArray(hass.states[id].attributes.entity_id));

export const openThings = (hass: HomeAssistant): string[] =>
  Object.values(hass.states)
    .filter((s) => counted(hass, s.entity_id))
    .filter((s) => {
      const domain = domainOf(s.entity_id);
      const cls = String(s.attributes.device_class ?? "");
      if (domain === "binary_sensor") return OPEN_CLASSES.has(cls) && s.state === "on";
      if (domain === "lock") return s.state === "unlocked" || s.state === "open";
      if (domain === "cover") return (cls === "garage" || cls === "gate") && s.state !== "closed";
      return false;
    })
    .map((s) => s.entity_id);

export const snapshot = (hass: HomeAssistant, ids: string[]): LightSnapshot[] =>
  ids.map((id) => {
    const s = hass.states[id];
    const data: Record<string, unknown> = {};
    if (typeof s.attributes.brightness === "number") data.brightness = s.attributes.brightness;
    const key = COLOR_KEYS[String(s.attributes.color_mode ?? "")];
    if (key && s.attributes[key] !== undefined && s.attributes[key] !== null) data[key] = s.attributes[key];
    return { entity_id: id, data };
  });

export const restoreCalls = (lights: LightSnapshot[]): { data: Record<string, unknown>; entity_id: string[] }[] => {
  const calls = new Map<string, { data: Record<string, unknown>; entity_id: string[] }>();
  for (const light of lights) {
    const key = JSON.stringify(light.data);
    const call = calls.get(key);
    if (call) call.entity_id.push(light.entity_id);
    else calls.set(key, { data: light.data, entity_id: [light.entity_id] });
  }
  return [...calls.values()];
};

export class WallViewHome extends WallViewCard<HomeConfig> {
  static styles = [
    tokens,
    css`
      :host {
        display: block;
        position: relative;
        height: 280px;
      }
      .clock {
        position: absolute;
        left: 0;
        right: 0;
        top: 4px;
        text-align: center;
        font-size: 88px;
        font-weight: 300;
        letter-spacing: -3px;
        line-height: 88px;
      }
      .date {
        position: absolute;
        left: 0;
        right: 0;
        top: 94px;
        text-align: center;
        font-size: 16px;
        color: var(--wv-text-2);
      }
      .vals {
        position: absolute;
        left: 12px;
        right: 12px;
        top: 122px;
        height: 36px;
        display: flex;
        justify-content: center;
        gap: 18px;
      }
      .v {
        display: flex;
        align-items: center;
        gap: 6px;
        font-size: 16px;
        font-weight: 500;
        color: var(--wv-primary-light);
      }
      .v span {
        color: var(--wv-text);
      }
      .slot {
        position: absolute;
        left: 12px;
        right: 12px;
        top: 164px;
        height: 56px;
        box-sizing: border-box;
        border-radius: 18px;
        background: var(--wv-card);
        border: 1px solid var(--wv-card-line);
        display: flex;
        align-items: center;
        gap: 10px;
        padding: 0 6px 0 10px;
      }
      .num {
        width: 36px;
        flex: none;
        text-align: center;
        font-size: 26px;
        font-weight: 600;
        color: var(--wv-warm);
      }
      .badge {
        width: 36px;
        height: 36px;
        border-radius: 18px;
        flex: none;
        display: grid;
        place-items: center;
        background: rgba(34, 197, 94, 0.18);
        color: var(--wv-success);
      }
      .badge.warn {
        background: rgba(245, 158, 11, 0.18);
        color: var(--wv-warning);
      }
      .tx {
        flex: 1;
        min-width: 0;
      }
      .tx div {
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
      }
      .tx div:first-child {
        font-size: 16px;
        font-weight: 600;
      }
      .tx div:last-child {
        font-size: 13px;
        color: var(--wv-text-2);
      }
      .tx .warn {
        color: var(--wv-warning) !important;
      }
      .pill {
        height: 44px;
        padding: 0 14px;
        border-radius: 22px;
        display: flex;
        align-items: center;
        gap: 6px;
        font: inherit;
        font-size: 16px;
        font-weight: 600;
        color: var(--wv-text);
        background: rgba(148, 163, 184, 0.16);
        border: 1px solid var(--wv-card-line);
        flex: none;
      }
      .pill[disabled] {
        opacity: 0.45;
      }
      .scenes {
        position: absolute;
        left: 12px;
        right: 12px;
        top: 228px;
        height: 56px;
        display: grid;
        grid-template-columns: repeat(4, 1fr);
        gap: 8px;
      }
      .scene {
        border-radius: 16px;
        background: var(--wv-card);
        border: 1px solid var(--wv-card-line);
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: 4px;
        font-size: 13px;
        font-weight: 500;
        color: var(--wv-text);
        overflow: hidden;
        position: relative;
      }
      .scene span {
        max-width: 62px;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
      }
      .scene svg {
        color: var(--wv-text-2);
      }
      .scene.done {
        border-color: rgba(34, 197, 94, 0.55);
        background: rgba(34, 197, 94, 0.14);
      }
      .scene.done svg {
        color: var(--wv-success);
      }
      .pressed::after {
        content: "";
        position: absolute;
        inset: 0;
        background: rgba(255, 255, 255, 0.08);
        pointer-events: none;
      }
    `,
  ];

  private lights: string[] = [];
  private open: string[] = [];
  private aggregateTimer = 0;
  private clockTimer = 0;
  private undo?: { lights: LightSnapshot[]; until: number; armedAt: number };
  private undoTimer = 0;
  private done = new Map<string, number>();

  entities(): readonly string[] {
    const c = this.config;
    return [c.weather, c.temperature, c.humidity, c.mode, ...(c.scenes ?? [])].filter((id): id is string => !!id);
  }

  protected validate(): void {}

  setActive(active: boolean): void {
    if (active === this.active) return;
    super.setActive(active);
    window.clearInterval(this.aggregateTimer);
    window.clearTimeout(this.clockTimer);
    if (!active) return;
    this.aggregate();
    this.aggregateTimer = window.setInterval(() => this.aggregate(), AGGREGATE_MS);
    this.tick();
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.setActive(false);
    window.clearTimeout(this.undoTimer);
  }

  private tick(): void {
    this.requestUpdate();
    const now = new Date();
    this.clockTimer = window.setTimeout(() => this.tick(), 60_000 - (now.getSeconds() * 1000 + now.getMilliseconds()) + 20);
  }

  private aggregate(): void {
    const hass = this.hass;
    if (!hass) return;
    const lights = lightsOnNow(hass);
    const open = openThings(hass);
    if (lights.join() !== this.lights.join() || open.join() !== this.open.join()) {
      this.lights = lights;
      this.open = open;
      this.requestUpdate();
    }
  }

  protected onTap(target: HTMLElement): void {
    const hass = this.hass;
    if (!hass) return;
    const action = target.dataset.press;
    if (action === "off" && this.lights.length) {
      const lights = snapshot(hass, this.lights);
      const ids = this.lights;
      this.lights = [];
      this.undo = { lights, until: Date.now() + UNDO_MS, armedAt: Date.now() + UNDO_ARM_MS };
      window.clearTimeout(this.undoTimer);
      this.undoTimer = window.setTimeout(() => this.endUndo(), UNDO_MS);
      window.setTimeout(() => this.requestUpdate(), UNDO_ARM_MS);
      this.command(ids, (h) => ids.every((id) => h.states[id]?.state !== "on"), () => hass.callService("light", "turn_off", {}, { entity_id: ids }));
      return;
    }
    if (action === "undo" && this.undo && Date.now() >= this.undo.armedAt) {
      const calls = restoreCalls(this.undo.lights);
      this.lights = this.undo.lights.map((l) => l.entity_id);
      this.endUndo();
      for (const call of calls) hass.callService("light", "turn_on", call.data, { entity_id: call.entity_id });
      return;
    }
    if (action?.startsWith("scene:")) {
      const id = action.slice(6);
      this.done.set(id, Date.now() + DONE_MS);
      window.setTimeout(() => this.requestUpdate(), DONE_MS);
      hass.callService(domainOf(id), "turn_on", {}, { entity_id: id });
      this.requestUpdate();
    }
  }

  private endUndo(): void {
    window.clearTimeout(this.undoTimer);
    this.undo = undefined;
    this.requestUpdate();
  }

  private value(hass: HomeAssistant, id: string | undefined, glyph: Parameters<typeof icon>[0]) {
    const s: HassEntity | undefined = id ? hass.states[id] : undefined;
    if (!s || s.state === "unavailable") return nothing;
    const text = domainOf(s.entity_id) === "weather" && typeof s.attributes.temperature === "number" ? `${new Intl.NumberFormat(hass.locale.language).format(s.attributes.temperature as number)} °C` : hass.formatEntityState ? hass.formatEntityState(s) : s.state;
    return html`<div class="v">${icon(glyph, 18)}<span>${text}</span></div>`;
  }

  private statusSlot(hass: HomeAssistant) {
    const lang = hass.locale.language;
    const openNames = this.open.map((id) => entityName(hass, hass.states[id]));
    if (this.undo) {
      const armed = Date.now() >= this.undo.armedAt;
      return html`<div class="badge">${icon("check")}</div><div class="tx"><div>${t(lang, "turned_off")}</div><div>${this.undo.lights.length} · ${this.rooms(hass, this.undo.lights.map((l) => l.entity_id))}</div></div>
        <button class="pill" data-press="undo" ?disabled=${!armed}>${icon("undo", 18)}${t(lang, "undo")}</button>`;
    }
    if (this.lights.length) {
      const second = openNames.length ? html`<div class="warn">${openNames.join(", ")}</div>` : html`<div>${this.rooms(hass, this.lights)}</div>`;
      return html`<div class="num">${this.lights.length}</div><div class="tx"><div>${lightsOn(lang, this.lights.length)}</div>${second}</div>
        <button class="pill" data-press="off" ?disabled=${this.disconnected}>${t(lang, "turn_off")}</button>`;
    }
    if (openNames.length) return html`<div class="badge warn">${icon("door")}</div><div class="tx"><div class="warn">${openNames[0]}</div><div>${openNames.slice(1).join(", ")}</div></div>`;
    return html`<div class="badge">${icon("check")}</div><div class="tx"><div>${t(lang, "all_lights_off")}</div><div></div></div>`;
  }

  private rooms(hass: HomeAssistant, ids: string[]): string {
    const names = [...new Set(ids.map((id) => areaOf(hass, id)).filter((a): a is string => !!a).map((a) => hass.areas[a]?.name ?? a))];
    return names.join(", ");
  }

  render() {
    const hass = this.hass;
    if (!hass || !this.config) return nothing;
    const lang = hass.locale.language;
    const now = new Date();
    const hour12 = hass.locale.time_format === "12";
    const clock = new Intl.DateTimeFormat(lang, { hour: "numeric", minute: "2-digit", hour12 }).format(now);
    const date = new Intl.DateTimeFormat(lang, { weekday: "long", day: "numeric", month: "long" }).format(now);
    const scenes = (this.config.scenes ?? []).filter((id) => hass.states[id]).slice(0, 4);
    return html`
      <div class="clock">${clock}</div>
      <div class="date">${date}</div>
      <div class="vals">${this.value(hass, this.config.weather, "cloudsun")}${this.value(hass, this.config.temperature, "thermo")}${this.value(hass, this.config.humidity, "drop")}</div>
      <div class="slot">${this.statusSlot(hass)}</div>
      <div class="scenes">
        ${scenes.map((id) => {
          const isDone = (this.done.get(id) ?? 0) > Date.now();
          return html`<div class="scene${isDone ? " done" : ""}" data-press=${`scene:${id}`}>${icon(isDone ? "check" : "home")}<span>${entityName(hass, hass.states[id])}</span></div>`;
        })}
      </div>
    `;
  }
}
