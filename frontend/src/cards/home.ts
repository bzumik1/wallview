import { css, html, nothing } from "lit";
import { keyed } from "lit/directives/keyed.js";
import { dateFormat, formatDate, formatTimeParts, numberFormat } from "../fmt";
import { domainOf, type HassEntity, type HomeAssistant } from "../hass";
import { lights, lightsOn, t } from "../i18n";
import { icon, type IconName } from "../icons";
import { entityName } from "../names";
import { sceneKey, source, verifyPress, SCENE_HOLD_MS } from "../press";
import { visible } from "../visibility";
import { areaOf, inScope, type DisplayedScope } from "../scope";
import type { CardConfig } from "../strategy";
import { disabledOpacity, tokens } from "../tokens";
import { FormatCache } from "../updates";
import { fire, WallViewCard } from "./base";

import { active, activityMetrics, discover, vacuumActions, type Activity } from "./activities";

const activityLabels = {
  en: {vacuum:"Vacuum",washer:"Washer",dryer:"Dryer",dishwasher:"Dishwasher",run:"Running",paused:"Paused",returning:"Returning",pause:"Pause",dock:"Dock",shortDock:"Dock",more:"More",back:"Back"},
  cs: {vacuum:"Vysavač",washer:"Pračka",dryer:"Sušička",dishwasher:"Myčka",run:"V provozu",paused:"Pozastaveno",returning:"Návrat",pause:"Pauza",dock:"Do stanice",shortDock:"Stanice",more:"Další",back:"Zpět"},
  fr: {vacuum:"Aspirateur",washer:"Lave-linge",dryer:"Sèche-linge",dishwasher:"Lave-vaisselle",run:"En marche",paused:"En pause",returning:"Retour",pause:"Pause",dock:"Retour à la base",shortDock:"Base",more:"Suite",back:"Retour"},
  es: {vacuum:"Robot aspirador",washer:"Lavadora",dryer:"Secadora",dishwasher:"Lavavajillas",run:"En marcha",paused:"En pausa",returning:"Volviendo",pause:"Pausa",dock:"A la base",shortDock:"Base",more:"Más",back:"Atrás"},
};

const doorbellLabels = { en: "Doorbell", cs: "Zvonek", fr: "Sonnette", es: "Timbre" };

const formats = new FormatCache();

export interface HomeConfig extends CardConfig {
  activities?: Activity[];
  doorbell?: boolean;
  hiddenAreas?: string[];
  displayed?: DisplayedScope;
  lightScope?: string[];
  scope?: ReadonlyMap<string, string>;
  shortcuts?: ("light" | "cover" | "climate")[];
  weather?: string;
  temperature?: string;
  humidity?: string;
  scenes?: string[];
  hold_scenes?: string[];
  mode?: string;
}

interface LightSnapshot {
  entity_id: string;
  data: Record<string, unknown>;
}

interface Candidates {
  entities: unknown;
  devices: unknown;
  areas: unknown;
  lights: string[];
  open: string[];
}

const AGGREGATE_MS = 500;
const UNDO_MS = 6000;
const UNDO_ARM_MS = 600;
const DONE_MS = 1500;
const HINT_MS = 1500;
const OPEN_CLASSES = new Set(["door", "window", "garage_door", "opening"]);
const COLOR_KEYS: Record<string, string> = { color_temp: "color_temp_kelvin", hs: "hs_color", rgb: "rgb_color", rgbw: "rgbw_color", rgbww: "rgbww_color", xy: "xy_color" };
const WEATHER_ICONS: Record<string, IconName> = { sunny: "sun", "clear-night": "moon", cloudy: "cloud", partlycloudy: "cloudsun", rainy: "rain", pouring: "rain", "lightning-rainy": "rain", snowy: "snow", "snowy-rainy": "snow", fog: "cloud" };

const counted = (hass: HomeAssistant, id: string): boolean => {
  const entry = hass.entities[id];
  if (!entry || entry.hidden || entry.entity_category) return false;
  return !(entry.device_id && hass.devices[entry.device_id]?.manufacturer === "WallView");
};

export const candidates = (hass: HomeAssistant): Candidates => {
  const lightIds: string[] = [];
  const open: string[] = [];
  for (const id of Object.keys(hass.entities)) {
    const dot = id.indexOf(".");
    const domain = id.slice(0, dot);
    if (domain !== "light" && domain !== "binary_sensor" && domain !== "lock" && domain !== "cover") continue;
    if (!counted(hass, id)) continue;
    const s = hass.states[id];
    if (!s) continue;
    const cls = String(s.attributes.device_class ?? "");
    if (domain === "light" && !Array.isArray(s.attributes.entity_id)) lightIds.push(id);
    else if (domain === "binary_sensor" && OPEN_CLASSES.has(cls)) open.push(id);
    else if (domain === "lock") open.push(id);
    else if (domain === "cover" && (cls === "garage" || cls === "gate")) open.push(id);
  }
  return { entities: hass.entities, devices: hass.devices, areas: hass.areas, lights: lightIds, open };
};

export const isOpen = (s: HassEntity | undefined): boolean => {
  if (!s) return false;
  const domain = domainOf(s.entity_id);
  if (domain === "binary_sensor") return s.state === "on";
  if (domain === "lock") return s.state === "unlocked" || s.state === "open";
  return s.state !== "closed" && s.state !== "unavailable";
};

export const snapshot = (hass: HomeAssistant, ids: string[]): LightSnapshot[] =>
  ids.map((id) => {
    const s = hass.states[id];
    const data: Record<string, unknown> = {};
    if (s.attributes.color_mode === "white") {
      data.white = typeof s.attributes.brightness === "number" ? s.attributes.brightness : true;
      return { entity_id: id, data };
    }
    if (typeof s.attributes.brightness === "number") data.brightness = s.attributes.brightness;
    const key = COLOR_KEYS[String(s.attributes.color_mode ?? "")];
    if (key && s.attributes[key] !== undefined && s.attributes[key] !== null) data[key] = s.attributes[key];
    return { entity_id: id, data };
  });

export const restoreCalls = (lightList: LightSnapshot[]): { data: Record<string, unknown>; entity_id: string[] }[] => {
  const calls = new Map<string, { data: Record<string, unknown>; entity_id: string[] }>();
  for (const light of lightList) {
    const key = JSON.stringify(light.data);
    const call = calls.get(key);
    if (call) call.entity_id.push(light.entity_id);
    else calls.set(key, { data: light.data, entity_id: [light.entity_id] });
  }
  return [...calls.values()];
};

const openIcon = (s: HassEntity): IconName => {
  const domain = domainOf(s.entity_id);
  if (domain === "lock") return "unlock";
  if (domain === "cover") return "garage";
  return s.attributes.device_class === "window" ? "window" : "door";
};

export function atmosphere(hass: HomeAssistant, id?: string, lit = 0) {
  const now = new Date();
  const parts = dateFormat("en", {timeZone:hass.config?.time_zone,month:"numeric",hour:"numeric",minute:"numeric",hourCycle:"h23"}).formatToParts(now);
  const part = (key:string) => Number(parts.find(p => p.type === key)?.value);
  const hour = part("hour") + part("minute") / 60;
  const weather = hass.states[id ?? ""]?.state ?? "";
  const sun = hass.states["sun.sun"];
  const night = sun?.state === "below_horizon" || (sun?.state !== "above_horizon" && (hour < 6 || hour >= 18));
  const direction = Number(sun?.attributes.azimuth);
  const travel = !night && Number.isFinite(direction) ? Math.min(1, Math.max(0, (direction - 60) / 240)) : Math.min(1, ((hour + (night ? 6 : 18)) % 24) / 12);
  const winter = part("month") % 12 < 3 || weather.includes("snow");
  const asset = (path: string) => new URL("dusk/" + path, import.meta.url);
  const house = asset("house.svg");
  house.hash = [winter && "winter", lit && "lit"].filter(Boolean).join("-");
  const effect = /^(rainy|pouring|snowy|snowy-rainy|cloudy|partlycloudy|fog|lightning|lightning-rainy)$/.test(weather) ? weather : night ? "night" : "";
  const weatherUrl = effect ? asset("weather.svg#" + effect).href : "";
  return { night, travel, house, effect, weatherUrl };
}

export class WallViewHome extends WallViewCard<HomeConfig> {
  static styles = [
    tokens,
    css`
      :host{display:block;position:relative;height:288px}
      .sky{position:absolute;inset:0 0 auto;height:148px;overflow:hidden;background:linear-gradient(var(--wv-surface),var(--wv-primary-light))}
      .sky img{position:absolute;inset:0;width:100%;height:100%}
      .sky i{position:absolute;width:18px;height:18px;border-radius:50%;background:var(--wv-warning-pale);transition:transform 60s linear}
      .sky.night{background:linear-gradient(var(--wv-surface),var(--wv-primary-fill))}
      .night i{background:var(--wv-text)}
      .home-label{position:absolute;top:3px;left:14px;font-size:12px;font-weight:600;color:var(--wv-text-2)}
      .clock{position:absolute;left:12px;right:0;top:22px;font-size:52px;font-weight:500;letter-spacing:-2px;line-height:58px;white-space:nowrap}
      .clock:has(.actions){right:12px;display:flex;align-items:center;gap:6px}
      .clock .time{overflow:hidden;text-overflow:ellipsis}
      .actions{display:flex;gap:6px;margin-left:auto;flex:none}
      .actions button{width:44px;height:44px;padding:0;background:var(--wv-elevated)}
      .actions button:active{background:var(--wv-muted-fill)}
      .actions button svg{color:var(--wv-primary-light)}
      .clock:has(small){font-size:41px}
      .date,.vals{white-space:nowrap;text-overflow:ellipsis;overflow:hidden}
      .scenes.shortcuts{grid-auto-flow:row;grid-template-columns:repeat(2,minmax(0,1fr));grid-auto-rows:1fr}
      .shortcuts button:last-child:nth-child(odd){grid-column:1/-1}
      .shortcuts button:active{background:var(--wv-muted-fill)}
      .shortcuts button{text-align:left;font:600 14px var(--wv-font);flex-direction:row;gap:8px;justify-content:flex-start;padding:0 10px;background:var(--wv-elevated)}
      .shortcuts button.lit svg{color:var(--wv-warning-pale)}
      @media not all and (max-aspect-ratio:5/7){
        .sky:has(~.busy){height:118px}
        .sky:has(~.busy) img{top:-30px;height:148px}
        :host:has(.shortcuts){height:306px}
        .scenes.shortcuts{top:198px;height:108px}
        :host:has(.shortcuts) .slot{top:136px;height:54px}
        :host:has(.shortcuts) .vals{top:98px}
      }
      @media(prefers-reduced-motion:reduce){.sky i{transition:none}}
      .clock small{font-size:14px;font-weight:400;letter-spacing:0;margin-inline-start:6px}
      .clock small.first{margin-inline-start:0;margin-inline-end:6px}
      .clock small.tight{font-size:13px}
      .date{display:flex;align-items:center;gap:8px;text-shadow:0 1px 3px var(--wv-surface);position:absolute;left:14px;right:6px;top:80px;font-size:14px;color:var(--wv-text)}
      .vals{position:absolute;left:12px;right:12px;top:112px;height:36px;display:flex;gap:12px}
      .v{display:flex;align-items:center;gap:6px;font-size:16px;font-weight:500;color:var(--wv-primary-light)}
      .v.sun{color:var(--wv-warning-pale)}
      .v span{color:var(--wv-text)}
      .slot{position:absolute;left:12px;right:12px;top:152px;height:64px;box-sizing:border-box;border-radius:18px;background:var(--wv-card);border:1px solid var(--wv-card-line);display:flex;align-items:center;gap:10px;padding:0 6px 0 10px}
      .vals.busy{top:102px;height:46px;gap:4px}
      .busy button{min-width:44px;background:var(--wv-elevated);color:var(--wv-primary-light);border:1px solid var(--wv-card-line);border-radius:14px;display:grid;place-content:center;font:600 14px var(--wv-font);padding:0 6px}
      .busy .v{min-width:0;gap:2px;font-size:14px}
      .busy .v span{overflow:hidden;text-overflow:ellipsis}
      .busy button:active{background:var(--wv-muted-fill)}
      .busy:has(.name){gap:8px}
      .busy .more{margin-left:auto;justify-items:center;flex:none;font-size:12px}
      .busy [aria-busy=true]{opacity:1;color:var(--wv-warning-pale)}
      .summary{display:flex;flex:1;min-width:0;gap:2px}
      .busy [data-press="vacuum"]{position:relative;justify-items:center;width:44px;padding:0;font-size:11px}
      .summary:has(button+button) .job{padding:0 2px}
      .summary:has(button+button) small{font-size:11px;letter-spacing:-.2px}
      .busy .job{position:relative;flex:1;display:block;overflow:hidden;text-overflow:ellipsis;color:var(--wv-text)}
      .job .progress{position:absolute;bottom:1px;left:8px;right:8px;height:2px;background:var(--wv-step-ring)}
      .progress i{display:block;height:100%;background:var(--wv-primary-light)}
      .job .name{display:block;white-space:normal;overflow-wrap:anywhere;font-size:12px;line-height:13px;max-height:26px;overflow:auto}
      .date .v{font-size:12px;gap:2px}
      .job small{line-height:13px;display:block;color:var(--wv-primary-light);font-size:12px;overflow:hidden;text-overflow:ellipsis}
      @media not all and (max-aspect-ratio:5/7){
        :host:has(.shortcuts) .vals.busy{top:88px;height:44px}
        :host:has(.shortcuts) .date:has(~.busy){top:68px;font-size:13px}
        :host:has(.shortcuts) .clock:has(~.busy){top:14px}
      }
      .num{width:36px;flex:none;text-align:center;font-size:26px;font-weight:600;color:var(--wv-warm)}
      .badge{width:36px;height:36px;border-radius:18px;flex:none;display:grid;place-items:center;background:rgba(var(--wv-success-rgb),.18);color:var(--wv-success)}
      .badge.warn{background:rgba(var(--wv-warning-rgb),.18);color:var(--wv-warning)}
      .tx{flex:1;min-width:0}
      .tx div{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
      .tx div:first-child{font-size:16px;font-weight:600}
      .tx div:last-child{font-size:13px;color:var(--wv-text-2)}
      .tx .warn{color:var(--wv-warning)!important}
      .pill{position:relative;overflow:hidden;height:44px;padding:0 14px;border-radius:22px;display:flex;align-items:center;gap:6px;font:inherit;font-size:16px;font-weight:600;color:var(--wv-text);background:rgba(var(--wv-neutral-rgb),.16);border:1px solid var(--wv-card-line);flex:none}
      .scenes{position:absolute;left:12px;right:12px;top:224px;height:64px;display:grid;grid-auto-flow:column;grid-auto-columns:minmax(0,1fr);gap:8px}
      .scene{position:relative;overflow:hidden;border-radius:16px;background:var(--wv-card);border:1px solid var(--wv-card-line);display:flex;flex-direction:column;align-items:center;justify-content:center;gap:4px;font-size:13px;font-weight:500;color:var(--wv-text)}
      .scene span{max-width:calc(100% - 6px);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
      .scene svg,.scene ha-icon{color:var(--wv-text-2)}
      .scene.done{border-color:rgba(var(--wv-success-rgb),.55);background:rgba(var(--wv-success-rgb),.14)}
      .scene.done svg{color:var(--wv-success)}
      .scene.failed span,.scene.failed svg{color:var(--wv-warning)}
      .scene.current{border:1.5px solid var(--wv-primary);background:rgba(var(--wv-primary-rgb),.16)}
      .scene.pending:not(.dim)::before{content:"…";position:absolute;top:0;right:4px;color:var(--wv-warning-pale);font-weight:700}
      .shortcuts button svg{color:var(--wv-primary-light);flex:none;padding:4px;border-radius:50%;background:rgba(var(--wv-primary-rgb),.16)}
      .shortcuts .lit svg{background:rgba(var(--wv-warning-rgb),.18)}
      .shortcuts .climate svg{color:var(--wv-accent);background:rgba(var(--wv-accent-rgb),.14)}
      .shortcuts [data-press="doorbell"] svg{color:var(--wv-error-pale);background:rgba(var(--wv-error-rgb),.16)}
      .shortcuts .caption{display:block;color:var(--wv-text-2);font-size:11px;font-weight:500}
      .shortcuts button div{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
      .scene.dim{opacity:${disabledOpacity};pointer-events:none}
      .scene .bar{position:absolute;left:0;bottom:0;height:4px;width:100%;background:var(--wv-primary);transform-origin:0 0;transform:scaleX(0)}
      .scene[data-holding] .bar{animation:fill ${SCENE_HOLD_MS}ms linear forwards;will-change:transform}
      @keyframes fill{to{transform:scaleX(1)}}
      [data-pressed]::after{content:"";position:absolute;inset:0;border-radius:inherit;background:var(--wv-pressed);pointer-events:none}
      @media (max-aspect-ratio: 5/7){
        :host{height:100%;display:flex;flex-direction:column;justify-content:center;gap:14px}
        .sky{top:max(0px,50% - 211px);height:186px}
        .home-label{top:max(3px,50% - 208px)}
        .clock,.date,.vals,.slot,.scenes{position:relative;inset:auto;margin:0 12px}
        .clock,.clock:has(.actions){inset:auto;line-height:72px}
        .vals.busy{top:auto;height:46px}
        .vals{height:auto;margin:4px 12px 0}
        .slot{margin:8px 12px 0;height:64px;flex:none}
        .scenes{margin:0 12px;height:72px;flex:none}
        .scenes.shortcuts{height:120px}
        .clock,.date,.vals,.slot,.scenes{flex-shrink:0}
      }
    `,
  ];

  #lightsOn: string[] = [];
  #pressed: string[] = [];
  #open: string[] = [];
  #cache?: Candidates;
  #jobs: Activity[] = [];
  #jobConfig?: HomeConfig;
  #jobStates: (HassEntity | undefined)[] = [];
  #activeIds = "";
  #page = 0;
  #selected?: string;
  #lastStates?: unknown;
  #aggregateTimer = 0;
  #clockTimer = 0;
  #undo?: { lights: LightSnapshot[]; armed: boolean; expiresAt: number };
  #undoTimer = 0;
  #feedback = new Map<string, { timer: number; kind: string }>();
  #rendered?: HomeConfig;
  #optimistic?: { add: string[]; remove: Set<string> };
  #modePending?: { option: string; timer: number };
  #modeFailed?: { option: string; until: number };
  #running = new Map<string, { timer: number; service: string }>();
  #clockKey = "";
  #periodFit?: { key: string; tight: boolean };

  static getStubConfig(hass: HomeAssistant): HomeConfig {
    const ids = Object.keys(hass.states);
    return { type: "custom:wallview-home", weather: ids.find((id) => domainOf(id) === "weather"), scenes: ids.filter((id) => domainOf(id) === "scene").slice(0, 4) };
  }

  static getConfigForm() {
    return {
      schema: [
        { name: "weather", selector: { entity: { domain: "weather" } } },
        { name: "temperature", selector: { entity: { domain: "sensor", device_class: "temperature" } } },
        { name: "humidity", selector: { entity: { domain: "sensor", device_class: "humidity" } } },
        { name: "scenes", selector: { entity: { multiple: true, domain: ["scene", "script"] } } },
        { name: "hold_scenes", selector: { entity: { multiple: true, domain: ["scene", "script"] } } },
        { name: "mode", selector: { entity: { domain: "input_select" } } },
      ],
    };
  }

  entities(): readonly string[] {
    const c = this.config;
    return ["sun.sun", c.weather, c.temperature, c.humidity, c.mode, ...(c.scenes ?? [])].filter((id): id is string => !!id);
  }

  protected validate(): void {}

  connectedCallback(): void {
    super.connectedCallback();
    if (!this.managed) this.setActive(true);
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.setActive(false);
    this.#forget();
    window.clearTimeout(this.#undoTimer);
  }

  setActive(active: boolean): void {
    if (active === this.active) return;
    super.setActive(active);
    window.clearInterval(this.#aggregateTimer);
    window.clearTimeout(this.#clockTimer);
    if (!active) return verifyPress(this, true);
    this.#lastStates = undefined;
    this.#aggregate();
    this.#aggregateTimer = window.setInterval(() => this.#aggregate(), AGGREGATE_MS);
    this.#tick();
  }

  refresh(): void {
    this.#lastStates = undefined;
    this.#aggregate();
    this.requestUpdate();
  }

  get #skipping(): boolean {
    return this.paused || document.hidden;
  }

  get #source(): HomeAssistant | undefined {
    return this.latest ?? this.hass;
  }

  #tick(): void {
    if (!this.#skipping) this.requestUpdate();
    const now = new Date();
    this.#clockTimer = window.setTimeout(() => this.#tick(), 60_000 - (now.getSeconds() * 1000 + now.getMilliseconds()) + 20);
  }

  #eligible(hass: HomeAssistant, id: string): boolean {
    const { lightScope } = this.config;
    return this.#included(hass, id) && (!lightScope || lightScope.includes(id));
  }

  #included(hass: HomeAssistant, id: string): boolean {
    const { displayed, hiddenAreas, scope } = this.config;
    if (hiddenAreas?.includes(areaOf(hass, id) ?? "")) return false;
    if (displayed) return displayed.allows(hass, id);
    return !id.startsWith("light.") || inScope(hass, id, scope);
  }

  #aggregate(): void {
    const hass = this.#source;
    if (!hass || this.#skipping) return;
    const changed = this.#cache?.entities !== hass.entities || this.#cache?.devices !== hass.devices || this.#cache?.areas !== hass.areas || this.#jobConfig !== this.config;
    if (!changed && hass.states === this.#lastStates && !this.config.displayed?.conditional) return;
    if (changed) {
      this.#jobConfig = this.config;
      this.#jobs = discover(hass, this.config?.activities, this.config?.hiddenAreas);
    }
    const states = this.#jobs.flatMap(a => [hass.states[a.entity], hass.states[a.progress ?? ""], hass.states[a.remaining ?? ""], hass.states[a.phase ?? ""]]);
    if (changed || states.some((s,i) => s !== this.#jobStates[i])) {
      const ids = this.#jobs.filter(a => active(a,hass.states[a.entity])).map(a => a.entity);
      if (ids.join() !== this.#activeIds) {
        this.#activeIds = ids.join();
        this.#page = 0;
        if (!ids.includes(this.#selected ?? "")) this.#selected = undefined;
      }
      this.#jobStates = states;
      this.requestUpdate();
    }
    this.#lastStates = hass.states;
    if (!this.#cache || changed) this.#cache = candidates(hass);
    let on = this.#cache.lights.filter((id) => hass.states[id]?.state === "on" && this.#eligible(hass, id));
    if (this.#optimistic) {
      const { add, remove } = this.#optimistic;
      on = [...new Set([...add.filter(id => this.#eligible(hass, id)), ...on.filter((id) => !remove.has(id))])].sort((a, b) => this.#cache!.lights.indexOf(a) - this.#cache!.lights.indexOf(b));
    }
    const open = this.#cache.open.filter((id) => isOpen(hass.states[id]) && this.#included(hass, id));
    if (on.join() !== this.#lightsOn.join() || open.join() !== this.#open.join()) {
      this.#lightsOn = on;
      this.#open = open;
      this.requestUpdate();
    }
    if (this.pending?.expected(hass)) this.hass = hass;
    this.#checkMode(hass);
  }

  #checkMode(hass: HomeAssistant): void {
    if (this.#modePending && this.config.mode && hass.states[this.config.mode]?.state === this.#modePending.option) {
      window.clearTimeout(this.#modePending.timer);
      this.#modePending = undefined;
      this.requestUpdate();
    }
  }

  set hass(hass: HomeAssistant | undefined) {
    super.hass = hass;
    if (hass) this.#checkMode(hass);
    verifyPress(this);
    this.#forget(hass);
  }

  get hass(): HomeAssistant | undefined {
    return super.hass;
  }

  setConfig(config: HomeConfig): void {
    verifyPress(this, true);
    super.setConfig(config);
    this.#rendered = undefined;
    this.#forget(this.hass);
  }

  get offline(): boolean {
    return super.offline;
  }

  set offline(value: boolean) {
    if (value) verifyPress(this, true);
    super.offline = value;
  }

  #forget(hass?: HomeAssistant): void {
    for (const map of [this.#running, this.#feedback]) {
      for (const id of map.keys()) {
        if (hass?.states[id] && (!/^(scene|script)\./.test(id) || this.config?.scenes?.includes(id))) continue;
        window.clearTimeout(map.get(id)?.timer);
        map.delete(id);
      }
    }
  }

  pressKey(target: HTMLElement): string | false {
    const action = target.dataset.press;
    if (!action?.startsWith("scene:")) return action ?? "";
    const id = action.slice(6);
    const hass = source(this);
    if (!this.active || this.offline || this.paused || this.#rendered !== this.config || this.#running.has(id) ||
      !hass || (this.config.mode && hass.states[this.config.mode]) || !this.config.scenes?.includes(id) || !/^(scene|script)\./.test(id)) return false;
    return sceneKey(this, target, id, !!this.config.hold_scenes?.includes(id), this.config);
  }

  released(id: string): void {
    this.#flash("hint", id, HINT_MS);
  }

  protected onLongPress(target: HTMLElement): void {
    if (target.dataset.hold && this.pressKey(target)) this.#runService(target.dataset.hold);
  }

  protected settled(): void {
    this.#optimistic = undefined;
    this.#lastStates = undefined;
    this.#aggregate();
  }

  #runService(id: string, service = "turn_on"): void {
    const hass = service === "turn_on" ? source(this) : this.#source;
    if (!hass?.connected || this.#running.has(id) || !hass.states[id] || hass.states[id].state === "unavailable") return;
    window.clearTimeout(this.#feedback.get(id)?.timer);
    this.#feedback.delete(id);
    const finish = (ok: boolean) => {
      if (this.#running.get(id)?.timer !== timer) return;
      window.clearTimeout(timer);
      this.#running.delete(id);
      this.#flash(ok ? "done" : "failed", id, ok ? DONE_MS : 4000);
    };
    const timer = window.setTimeout(() => finish(false), 5000);
    this.#running.set(id, { timer, service });
    this.requestUpdate();
    hass.callService(domainOf(id), service, {}, { entity_id: id }).then(() => finish(true), () => finish(false));
  }

  #flash(kind: string, id: string, ms: number): void {
    window.clearTimeout(this.#feedback.get(id)?.timer);
    const timer = window.setTimeout(() => {
      this.#feedback.delete(id);
      this.requestUpdate();
    }, ms);
    this.#feedback.set(id, { kind, timer });
    this.requestUpdate();
  }

  #capture(ids: string[], state: string) {
    const h = this.#source!;
    this.#pressed = ids.filter(id => h.states[id]?.state === state && this.#eligible(h, id));
  }

  protected onTap(target: HTMLElement): void {
    const hass = this.hass;
    if (!hass || this.disconnected || !this.#source?.connected || (this.config.visibility && !visible(this.#source, this.config.visibility))) return;
    const action = target.dataset.press;
    if (action === "vacuum") {
      target.click();
      return;
    }
    if (action === "doorbell" && this.managed && this.config.doorbell === true && !this.offline) {
      fire(this, "wallview-doorbell");
      return;
    }
    const source = this.#source;
    if (action === "off") {
      const ids = this.#pressed.filter(id => source.states[id]?.state === "on" && this.#eligible(source, id));
      if (!ids.length) return;
      const lightList = snapshot(source, ids);
      this.#lightsOn = [];
      this.#optimistic = { add: [], remove: new Set(ids) };
      const now = Date.now();
      const undo = { lights: lightList, armed: false, expiresAt: now + UNDO_MS };
      this.#undo = undo;
      window.clearTimeout(this.#undoTimer);
      this.#undoTimer = window.setTimeout(() => this.#endUndo(), UNDO_MS);
      window.setTimeout(() => {
        undo.armed = true;
        this.requestUpdate();
      }, UNDO_ARM_MS);
      this.command((h) => ids.every((id) => h.states[id]?.state !== "on"), () => source.callService("light", "turn_off", {}, { entity_id: ids }));
      return;
    }
    if (action === "undo" && this.#undo?.armed) {
      const lightList = this.#undo.lights.filter(({ entity_id: id }) =>
        this.#pressed.includes(id) && source.states[id]?.state === "off" && this.#eligible(source, id));
      const expired = Date.now() >= this.#undo.expiresAt;
      this.#endUndo();
      if (expired || !lightList.length) return;
      const ids = lightList.map((l) => l.entity_id);
      this.#lightsOn = ids;
      this.#optimistic = { add: ids, remove: new Set() };
      this.command(
        (h) => ids.every((id) => h.states[id]?.state === "on"),
        () => Promise.all(restoreCalls(lightList).map((call) => source.callService("light", "turn_on", call.data, { entity_id: call.entity_id }))),
      );
      return;
    }
    if (action?.startsWith("scene:")) {
      const id = action.slice(6);
      if (!target.dataset.hold && this.pressKey(target)) this.#runService(id);
      return;
    }
    if (action?.startsWith("mode:") && this.config.mode && !this.#modePending && hass.states[this.config.mode]?.state !== "unavailable") {
      const option = action.slice(5);
      const id = this.config.mode;
      const fail = () => {
        if (!this.#modePending) return;
        window.clearTimeout(this.#modePending.timer);
        this.#modePending = undefined;
        this.#modeFailed = { option, until: Date.now() + 4000 };
        window.setTimeout(() => this.requestUpdate(), 4000);
        this.requestUpdate();
      };
      this.#modePending = { option, timer: window.setTimeout(fail, 5000) };
      this.#modeFailed = undefined;
      this.requestUpdate();
      hass.callService("input_select", "select_option", { option }, { entity_id: id }).catch(fail);
    }
  }

  #endUndo(): void {
    window.clearTimeout(this.#undoTimer);
    this.#undo = undefined;
    this.requestUpdate();
  }

  #value(hass: HomeAssistant, id: string | undefined, glyph: IconName) {
    const s = id ? hass.states[id] : undefined;
    if (!s || ["unavailable", "unknown", ""].includes(s.state)) return nothing;
    if (domainOf(s.entity_id) === "weather") {
      const temp = s.attributes.temperature;
      if (typeof temp !== "number" || !Number.isFinite(temp)) return nothing;
      const text = formats.attribute(hass, s.entity_id, "temperature") ?? `${numberFormat(hass.locale.language).format(temp)} ${String(s.attributes.temperature_unit ?? hass.config?.unit_system?.temperature ?? "°C")}`;
      const weatherIcon = WEATHER_ICONS[s.state] ?? "cloudsun";
      return html`<div class="v${weatherIcon === "sun" || weatherIcon === "cloudsun" ? " sun" : ""}">${icon(weatherIcon, 18)}<span>${text}</span></div>`;
    }
    return html`<div class="v">${icon(glyph, 18)}<span>${formats.state(hass, s.entity_id)}</span></div>`;
  }

  #values(hass: HomeAssistant) {
    const h = this.#source ?? hass;
    const labels = activityLabels[h.locale.language.split("-")[0] as keyof typeof activityLabels] ?? activityLabels.en;
    const jobs = this.showsOffline ? [] : this.#jobs.filter(a => active(a,h.states[a.entity]));
    const pages = Math.ceil(jobs.length / 2);
    const outside = this.#value(hass, this.config.weather, "cloudsun");
    const weather = [outside, this.#value(hass, this.config.temperature, "thermo"), this.#value(hass, this.config.humidity, "drop")].filter(value => value !== nothing);
    const count = pages + Number(weather.length > 0);
    const current = this.#page;
    const page = current < count ? current : 0;
    const selected = jobs.find(a => a.entity === this.#selected);
    const show = (next: number, id?: string) => {
      this.#page = next;
      this.#selected = id;
      this.requestUpdate();
    };
    const visible = jobs.slice(page*2,page*2+2);
    const name = (a: Activity) => a.name || (a.kind === "vacuum" && h.states[a.entity].attributes.friendly_name) || labels[a.kind];
    const job = (a: Activity, compact = false) => {
      const id = a.entity;
      const state = h.states[id].state;
      const label = name(a);
      const status = /^pause/i.test(state) ? labels.paused : state === "returning" ? labels.returning : labels.run;
      const metrics = activityMetrics(h, a, compact);
      const phase = selected && status === labels.run && h.states[a.phase ?? ""];
      const detail = phase && !/^(none|idle|finish|finished|unknown|unavailable)$/.test(phase.state) && h.formatEntityState?.(phase);
      const failed = this.#feedback.get(id)?.kind === "failed";
      return html`<button class="job" @click=${() => show(page, selected ? undefined : id)}>${selected ? html`<span class="name">${detail ? label + " · " + detail : label}</span>` : label}<small>${failed ? t(h.locale.language,"not_responding") : metrics.text || status}</small>
        ${!failed && metrics.progress !== undefined ? html`<span class="progress"><i style="width:${metrics.progress}%"></i></span>` : nothing}</button>`;
    };
    const control = (a: Activity, service: "pause" | "return_to_base") => {
      const id = a.entity;
      const pause = service === "pause";
      if (a.kind !== "vacuum" || !vacuumActions(h.states[id])[service]) return nothing;
      const pending = this.#running.get(id)?.service === service;
      const label = pause ? labels.pause : selected ? labels.dock : labels.dock + " · " + name(a);
      return keyed(id, html`<button data-press="vacuum" aria-busy=${pending} aria-label=${label}
        ?disabled=${!h.connected || this.#running.has(id)} @click=${(event: MouseEvent) => {
        if (event.detail || !this.active || this.#skipping || !(event.currentTarget as HTMLElement).isConnected) return;
        if (current !== this.#page || selected?.entity !== this.#selected || this.#jobConfig !== this.config) return;
        const source = this.#source;
        if (source?.connected && !this.offline && vacuumActions(source.states[id])[service]) this.#runService(id,service);
      }}>${pending ? icon("more") : pause ? icon("pause") : html`<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 13v7h16v-7M12 3v12m-5-5 5 5 5-5"/></svg>`}${!selected ? labels.shortDock : nothing}</button>`);
    };
    const date = html`<div class="date">${formatDate(hass)}${jobs.length && (selected || page !== pages) ? outside : nothing}</div>`;
    if (!jobs.length) return html`${date}<div class="vals">${weather}</div>`;
    return html`${date}<div class="vals busy">${selected ? html`
      <button aria-label=${labels.back} @click=${() => show(page)}>${icon("back")}</button>
      ${job(selected)}${control(selected,"pause")}${control(selected,"return_to_base")}` : html`
      ${page === pages ? weather : visible.map(a => {
        const dock = control(a,"return_to_base");
        return html`<div class="summary">${job(a, dock !== nothing && visible.length > 1)}${dock}</div>`;
      })}
      ${count > 1 ? html`<button class="more" aria-label=${labels.more} @click=${() => show((page+1)%count)}>${icon("more", 18)}${jobs.length}</button>` : nothing}`}</div>`;
  }

  #statusSlot(hass: HomeAssistant) {
    const lang = hass.locale.language;
    const source = this.#source ?? hass;
    if (this.showsOffline) return html`<div class="badge warn">${icon("unlink")}</div><div class="tx"><div>${t(lang, "connecting_short")}</div><div>${t(lang, "to_home_assistant")}</div></div>`;
    const openNames = this.#open.filter((id) => source.states[id]).map((id) => entityName(source, source.states[id]));
    if (this.#undo) {
      const armed = this.#undo.armed;
      const ids = this.#undo.lights.map((l) => l.entity_id).filter(id => this.#eligible(source, id));
      return html`<div class="badge">${icon("check")}</div><div class="tx"><div>${t(lang, "turned_off")}</div><div>${lights(lang, ids.length)} · ${this.#rooms(source, ids)}</div></div>
        <button class="pill" data-press="undo" @pointerdown=${() => this.#capture(ids, "off")} ?disabled=${!armed || !ids.length}>${icon("undo", 18)}${t(lang, "undo")}</button>`;
    }
    if (this.#lightsOn.length) {
      const ids = this.#lightsOn;
      const rooms = this.#rooms(source, ids);
      const second = this.failed
        ? html`<div class="warn">${t(lang, "not_responding")}</div>`
        : openNames.length
          ? html`<div><span class="warn">${openNames.join(", ")}</span>${rooms ? ` · ${rooms}` : ""}</div>`
          : html`<div>${rooms}</div>`;
      return html`<div class="num">${this.#lightsOn.length}</div><div class="tx"><div>${lightsOn(lang, this.#lightsOn.length)}</div>${second}</div>
        <button class="pill" data-press="off" @pointerdown=${() => this.#capture(ids, "on")}>${t(lang, "turn_off")}</button>`;
    }
    if (openNames.length) {
      const first = source.states[this.#open[0]];
      const state = formats.state(source, first.entity_id);
      return html`<div class="badge warn">${icon(openIcon(first))}</div><div class="tx"><div class="warn">${openNames[0]}</div><div>${state}${openNames.length > 1 ? ` · ${openNames.slice(1).join(", ")}` : ""}</div></div>`;
    }
    return html`<div class="badge">${icon("check")}</div><div class="tx"><div>${t(lang, "all_lights_off")}</div><div></div></div>`;
  }

  #rooms(hass: HomeAssistant, ids: string[]): string {
    const names = [...new Set(ids.map((id) => areaOf(hass, id)).filter((a): a is string => !!a).map((a) => hass.areas[a]?.name ?? a))];
    return names.join(", ");
  }

  #scenes(hass: HomeAssistant) {
    const lang = hass.locale.language;
    const mode = this.config.mode ? hass.states[this.config.mode] : undefined;
    if (mode) {
      const all = (mode.attributes.options as string[] | undefined) ?? [];
      const options = all.slice(0, 4);
      const shown = this.#modePending?.option ?? mode.state;
      if (!options.includes(shown) && all.includes(shown)) options[3] = shown;
      const failedOption = this.#modeFailed && this.#modeFailed.until > Date.now() ? this.#modeFailed.option : undefined;
      const dim = this.showsOffline || mode.state === "unavailable";
      return options.map((option) => {
        const current = shown === option;
        const failed = failedOption === option;
        return html`<div class="scene${current ? " current" : ""}${failed ? " failed" : ""}${dim ? " dim" : ""}${current && this.#modePending ? " pending" : ""}" data-press=${`mode:${option}`}>${icon(failed ? "alert" : "sparkle")}<span>${option}</span></div>`;
      });
    }
    return (this.config.scenes ?? [])
      .filter((id) => hass.states[id])
      .slice(0, 4)
      .map((id) => {
        const feedback = this.#feedback.get(id)?.kind;
        const isDone = feedback === "done";
        const failed = feedback === "failed";
        const hinted = feedback === "hint";
        const held = (this.config.hold_scenes ?? []).includes(id);
        const userIcon = hass.entities[id]?.icon ?? (hass.states[id].attributes.icon as string | undefined);
        const glyph = isDone ? icon("check") : failed ? icon("alert") : userIcon ? html`<ha-icon .icon=${userIcon} style="--mdc-icon-size: 22px; width: 22px; height: 22px; display: block"></ha-icon>` : icon("sparkle");
        const label = hinted ? t(lang, "hold") : entityName(hass, hass.states[id]);
        const running = this.#running.has(id);
        const dim = this.showsOffline || hass.states[id].state === "unavailable";
        return html`<div class="scene${isDone ? " done" : ""}${failed ? " failed" : ""}${dim ? " dim" : ""}${running ? " pending" : ""}" data-press=${`scene:${id}`} data-scene=${id} data-state=${hass.states[id].state} data-hold=${held ? id : nothing}>${glyph}<span>${label}</span>${held ? html`<i class="bar"></i>` : nothing}</div>`;
      });
  }

  #clock(hass: HomeAssistant) {
    const { time, period, periodFirst } = formatTimeParts(hass);
    if (!period) return time;
    this.#clockKey = `${time.length}|${period}`;
    const tight = this.#periodFit?.key === this.#clockKey && this.#periodFit.tight ? " tight" : "";
    return periodFirst ? html`<small class=${`first${tight}`}>${period}</small>${time}` : html`${time}<small class=${tight.trim()}>${period}</small>`;
  }

  protected firstUpdated(): void {
    const measureAgain = () => {
      this.#periodFit = undefined;
      this.requestUpdate();
    };
    void document.fonts?.ready?.then(measureAgain, measureAgain);
  }

  protected updated(): void {
    this.#rendered = this.config;
    verifyPress(this);
    const clock = this.renderRoot.querySelector<HTMLElement>(".clock");
    if (!clock?.querySelector("small") || !clock.clientWidth || this.#periodFit?.key === this.#clockKey) return;
    const time = clock.querySelector<HTMLElement>(".time") ?? clock;
    const tight = time.scrollWidth > time.clientWidth;
    this.#periodFit = { key: this.#clockKey, tight };
    if (tight) this.requestUpdate();
  }

  render() {
    const hass = this.hass;
    if (!hass || !this.config) return nothing;
    const { night, travel, house, effect, weatherUrl } = atmosphere(hass, this.config.weather, this.#lightsOn.length);
    const scenes = this.#scenes(hass);
    const grid = this.managed && !scenes.length ? this.config.shortcuts : undefined;
    const bell = this.managed && this.config.doorbell === true;
    const header = this.managed && (!grid || (bell && grid.length >= 3));
    const label = doorbellLabels[hass.locale.language.split("-")[0] as keyof typeof doorbellLabels] ?? doorbellLabels.en;
    const rooms = html`<button class="scene" aria-label=${t(hass.locale.language,"rooms")} @click=${() => fire(this,"wallview-index")}>${icon("grid")}${header ? nothing : t(hass.locale.language,"rooms")}</button>`;
    const doorbell = !bell ? nothing : html`<button class="scene" data-press="doorbell" aria-label=${label}
      ?disabled=${this.showsOffline || this.disconnected || !this.#source?.connected}
      @click=${(event: MouseEvent) => { if (event.detail === 0) this.onTap(event.currentTarget as HTMLElement); }}>
      <svg aria-hidden="true" width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M6 9a6 6 0 0 1 12 0c0 5 2 6 2 8H4c0-2 2-3 2-8M10 20a2.5 2.5 0 0 0 4 0"/></svg>
      ${grid ? label : nothing}</button>`;
    return html`
      <div class="sky ${night ? "night" : ""}" aria-hidden="true">
        ${((!effect && hass.states[this.config.weather ?? ""]?.state === "sunny") || effect === "night" || effect === "partlycloudy") ? html`<i style="transform:translate(${166 + 95 * travel}px,${3 - 2 * Math.sin(Math.PI * travel)}px)"></i>` : nothing}
        <img alt="" src=${house.href}>
        ${effect ? html`<img alt="" src=${weatherUrl}>` : nothing}
      </div>
      <div class="home-label">${t(hass.locale.language,"home")}</div>
      <div class="clock">${header ? html`<span class="time">${this.#clock(hass)}</span><div class="actions">${grid ? nothing : doorbell}${rooms}</div>` : this.#clock(hass)}</div>
      ${this.#values(hass)}
      <div class="slot">${this.#statusSlot(hass)}</div>
      ${grid ? html`<div class="scenes shortcuts">
        ${grid.map((key,i) => html`<button class=${`scene ${key}${key === "light" && this.#lightsOn.length ? " lit" : ""}`} @click=${() => fire(this, "wallview-jump", { page: i + 1 })}>${icon(key==="light"?"bulbs":key==="cover"?"blinds":"thermo")}<div>${t(hass.locale.language,key)}<small class="caption">${key === "light" && this.#lightsOn.length ? `${this.#lightsOn.length} ${t(hass.locale.language,"lights_on_short")}` : t(hass.locale.language,"rooms")}</small></div></button>`)}
        ${doorbell}
        ${header ? nothing : rooms}
      </div>` : html`<div class="scenes">${scenes}</div>`}
    `;
  }
}
