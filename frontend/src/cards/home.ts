import { css, html, nothing } from "lit";
import { formatDate, formatTimeParts, numberFormat } from "../fmt";
import { FONT_FAMILY } from "../font";
import { domainOf, type HassEntity, type HomeAssistant } from "../hass";
import { lights, lightsOn, t } from "../i18n";
import { icon, type IconName } from "../icons";
import { entityName } from "../names";
import type { CardConfig } from "../strategy";
import { disabledOpacity, tokens } from "../tokens";
import { FormatCache } from "../updates";
import { WallViewCard } from "./base";

const formats = new FormatCache();

export interface HomeConfig extends CardConfig {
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
  lights: string[];
  open: string[];
}

const AGGREGATE_MS = 500;
const UNDO_MS = 6000;
const UNDO_ARM_MS = 600;
const DONE_MS = 1500;
const HOLD_MS = 1000;
const HINT_MS = 1500;
const OPEN_CLASSES = new Set(["door", "window", "garage_door", "opening"]);
const COLOR_KEYS: Record<string, string> = { color_temp: "color_temp_kelvin", hs: "hs_color", rgb: "rgb_color", rgbw: "rgbw_color", rgbww: "rgbww_color", xy: "xy_color" };
const WEATHER_ICONS: Record<string, IconName> = { sunny: "sun", "clear-night": "moon", cloudy: "cloud", partlycloudy: "cloudsun", rainy: "rain", pouring: "rain", "lightning-rainy": "rain", snowy: "snow", "snowy-rainy": "snow", fog: "cloud" };

const counted = (hass: HomeAssistant, id: string): boolean => {
  const entry = hass.entities[id];
  if (!entry || entry.hidden || entry.entity_category) return false;
  return !(entry.device_id && hass.devices[entry.device_id]?.manufacturer === "WallView");
};

const areaOf = (hass: HomeAssistant, id: string): string | undefined => {
  const entry = hass.entities[id];
  return entry?.area_id ?? (entry?.device_id ? hass.devices[entry.device_id]?.area_id ?? undefined : undefined);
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
  return { entities: hass.entities, devices: hass.devices, lights: lightIds, open };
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

export class WallViewHome extends WallViewCard<HomeConfig> {
  static styles = [
    tokens,
    css`
      :host{display:block;position:relative;height:288px}
      .clock{position:absolute;left:0;right:0;top:4px;text-align:center;font-size:88px;font-weight:300;letter-spacing:-3px;line-height:88px;white-space:nowrap}
      .clock small{font-size:26px;font-weight:400;letter-spacing:0;margin-inline-start:6px}
      .clock small.first{margin-inline-start:0;margin-inline-end:6px}
      .clock small.tight{font-size:16px}
      .date{position:absolute;left:0;right:0;top:94px;text-align:center;font-size:16px;color:var(--wv-text-2)}
      .vals{position:absolute;left:12px;right:12px;top:122px;height:36px;display:flex;justify-content:center;gap:18px}
      .v{display:flex;align-items:center;gap:6px;font-size:16px;font-weight:500;color:var(--wv-primary-light)}
      .v.sun{color:var(--wv-warning-pale)}
      .v span{color:var(--wv-text)}
      .slot{position:absolute;left:12px;right:12px;top:164px;height:56px;box-sizing:border-box;border-radius:18px;background:var(--wv-card);border:1px solid var(--wv-card-line);display:flex;align-items:center;gap:10px;padding:0 6px 0 10px}
      .num{width:36px;flex:none;text-align:center;font-size:26px;font-weight:600;color:var(--wv-warm)}
      .badge{width:36px;height:36px;border-radius:18px;flex:none;display:grid;place-items:center;background:rgba(var(--wv-success-rgb),.18);color:var(--wv-success)}
      .badge.warn{background:rgba(var(--wv-warning-rgb),.18);color:var(--wv-warning)}
      .tx{flex:1;min-width:0}
      .tx div{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
      .tx div:first-child{font-size:16px;font-weight:600}
      .tx div:last-child{font-size:13px;color:var(--wv-text-2)}
      .tx .warn{color:var(--wv-warning)!important}
      .pill{position:relative;overflow:hidden;height:44px;padding:0 14px;border-radius:22px;display:flex;align-items:center;gap:6px;font:inherit;font-size:16px;font-weight:600;color:var(--wv-text);background:rgba(var(--wv-neutral-rgb),.16);border:1px solid var(--wv-card-line);flex:none}
      .scenes{position:absolute;left:12px;right:12px;top:228px;height:56px;display:grid;grid-template-columns:repeat(4,1fr);gap:8px}
      .scene{position:relative;overflow:hidden;border-radius:16px;background:var(--wv-card);border:1px solid var(--wv-card-line);display:flex;flex-direction:column;align-items:center;justify-content:center;gap:4px;font-size:13px;font-weight:500;color:var(--wv-text)}
      .scene span{max-width:66px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
      .scene svg,.scene ha-icon{color:var(--wv-text-2)}
      .scene.done{border-color:rgba(var(--wv-success-rgb),.55);background:rgba(var(--wv-success-rgb),.14)}
      .scene.done svg{color:var(--wv-success)}
      .scene.failed span,.scene.failed svg{color:var(--wv-warning)}
      .scene.current{border:1.5px solid var(--wv-primary);background:rgba(var(--wv-primary-rgb),.16)}
      .scene.pending:not(.dim){opacity:.6}
      .scene.dim{opacity:${disabledOpacity};pointer-events:none}
      .scene .bar{position:absolute;left:0;bottom:0;height:4px;width:100%;background:var(--wv-primary);transform-origin:0 0;transform:scaleX(0)}
      .scene[data-holding] .bar{animation:fill ${HOLD_MS}ms linear forwards;will-change:transform}
      @keyframes fill{to{transform:scaleX(1)}}
      [data-pressed]::after{content:"";position:absolute;inset:0;border-radius:inherit;background:var(--wv-pressed);pointer-events:none}
      @media (max-aspect-ratio: 5/7){
        :host{height:100%;display:flex;flex-direction:column;justify-content:center;gap:14px}
        .clock,.date,.vals,.slot,.scenes{position:static}
        .clock{font-size:104px;line-height:104px}
        .vals{height:auto;margin:4px 12px 0}
        .slot{margin:8px 12px 0;height:64px;flex:none}
        .scenes{margin:0 12px;height:72px;flex:none}
      }
    `,
  ];

  private lightsOn: string[] = [];
  private open: string[] = [];
  private cache?: Candidates;
  private lastStates?: unknown;
  private aggregateTimer = 0;
  private clockTimer = 0;
  private undo?: { lights: LightSnapshot[]; armedAt: number };
  private undoTimer = 0;
  private done = new Map<string, number>();
  private failedScene = new Map<string, number>();
  private hint = new Map<string, number>();
  private holding?: { id: string; pointer: number; x: number; y: number; timer: number };
  private optimistic?: { add: string[]; remove: Set<string> };
  private modePending?: { option: string; timer: number };
  private modeFailed?: { option: string; until: number };
  private running = new Map<string, number>();
  private clockKey = "";
  private periodFit?: { key: string; tight: boolean };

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
    return [c.weather, c.temperature, c.humidity, c.mode, ...(c.scenes ?? [])].filter((id): id is string => !!id);
  }

  protected validate(): void {}

  connectedCallback(): void {
    super.connectedCallback();
    if (!this.managed) this.setActive(true);
    this.addEventListener("pointerdown", this.holdStart);
    this.addEventListener("pointermove", this.holdMove);
    this.addEventListener("pointerup", this.holdEnd);
    this.addEventListener("pointercancel", this.holdEnd);
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.setActive(false);
    window.clearTimeout(this.undoTimer);
    this.removeEventListener("pointerdown", this.holdStart);
    this.removeEventListener("pointermove", this.holdMove);
    this.removeEventListener("pointerup", this.holdEnd);
    this.removeEventListener("pointercancel", this.holdEnd);
  }

  setActive(active: boolean): void {
    if (active === this.active) return;
    super.setActive(active);
    window.clearInterval(this.aggregateTimer);
    window.clearTimeout(this.clockTimer);
    if (!active) return;
    this.lastStates = undefined;
    this.aggregate();
    this.aggregateTimer = window.setInterval(() => this.aggregate(), AGGREGATE_MS);
    this.tick();
  }

  refresh(): void {
    this.lastStates = undefined;
    this.aggregate();
    this.requestUpdate();
  }

  private get skipping(): boolean {
    return this.paused || document.hidden;
  }

  private get source(): HomeAssistant | undefined {
    return this.latest ?? this.hass;
  }

  private tick(): void {
    if (!this.skipping) this.requestUpdate();
    const now = new Date();
    this.clockTimer = window.setTimeout(() => this.tick(), 60_000 - (now.getSeconds() * 1000 + now.getMilliseconds()) + 20);
  }

  private aggregate(): void {
    const hass = this.source;
    if (!hass || hass.states === this.lastStates || this.skipping) return;
    this.lastStates = hass.states;
    if (!this.cache || this.cache.entities !== hass.entities || this.cache.devices !== hass.devices) this.cache = candidates(hass);
    let on = this.cache.lights.filter((id) => hass.states[id]?.state === "on");
    if (this.optimistic) {
      const { add, remove } = this.optimistic;
      on = [...new Set([...add, ...on.filter((id) => !remove.has(id))])].sort((a, b) => this.cache!.lights.indexOf(a) - this.cache!.lights.indexOf(b));
    }
    const open = this.cache.open.filter((id) => isOpen(hass.states[id]));
    if (on.join() !== this.lightsOn.join() || open.join() !== this.open.join()) {
      this.lightsOn = on;
      this.open = open;
      this.requestUpdate();
    }
    if (this.pending?.expected(hass)) this.hass = hass;
    this.checkMode(hass);
  }

  private checkMode(hass: HomeAssistant): void {
    if (this.modePending && this.config.mode && hass.states[this.config.mode]?.state === this.modePending.option) {
      window.clearTimeout(this.modePending.timer);
      this.modePending = undefined;
      this.requestUpdate();
    }
  }

  set hass(hass: HomeAssistant | undefined) {
    super.hass = hass;
    if (hass) this.checkMode(hass);
  }

  get hass(): HomeAssistant | undefined {
    return super.hass;
  }

  private holdStart = (event: PointerEvent): void => {
    const target = event.composedPath().find((n) => n instanceof HTMLElement && n.dataset.hold) as HTMLElement | undefined;
    if (!target || !event.isPrimary || this.disconnected) return;
    const id = target.dataset.hold!;
    const timer = window.setTimeout(() => {
      if (this.holding?.id !== id) return;
      this.holding = undefined;
      target.removeAttribute("data-holding");
      this.runScene(id);
    }, HOLD_MS);
    this.holding = { id, pointer: event.pointerId, x: event.clientX, y: event.clientY, timer };
    target.toggleAttribute("data-holding", true);
  };

  private holdMove = (event: PointerEvent): void => {
    if (this.holding && event.pointerId === this.holding.pointer && Math.hypot(event.clientX - this.holding.x, event.clientY - this.holding.y) > 10) this.holdCancel();
  };

  private holdEnd = (event: PointerEvent): void => {
    const id = this.holding?.id;
    this.holdCancel();
    if (id && event.type === "pointerup") this.flash(this.hint, id, HINT_MS);
  };

  protected onLongPress(): void {}

  private holdCancel(): void {
    if (!this.holding) return;
    window.clearTimeout(this.holding.timer);
    this.renderRoot.querySelector("[data-holding]")?.removeAttribute("data-holding");
    this.holding = undefined;
  }

  protected settled(): void {
    this.optimistic = undefined;
    this.lastStates = undefined;
    this.aggregate();
  }

  private runScene(id: string): void {
    const hass = this.hass;
    if (!hass || this.disconnected || this.running.has(id) || hass.states[id]?.state === "unavailable") return;
    const timer = window.setTimeout(() => {
      this.running.delete(id);
      this.flash(this.failedScene, id, 4000);
    }, 5000);
    this.running.set(id, timer);
    this.requestUpdate();
    hass
      .callService(domainOf(id), "turn_on", {}, { entity_id: id })
      .then(() => {
        if (!this.running.has(id)) return;
        window.clearTimeout(this.running.get(id));
        this.running.delete(id);
        this.flash(this.done, id, DONE_MS);
      })
      .catch(() => {
        if (!this.running.has(id)) return;
        window.clearTimeout(this.running.get(id));
        this.running.delete(id);
        this.flash(this.failedScene, id, 4000);
      });
  }

  private flash(map: Map<string, number>, id: string, ms: number): void {
    map.set(id, Date.now() + ms);
    window.setTimeout(() => this.requestUpdate(), ms);
    this.requestUpdate();
  }

  protected onTap(target: HTMLElement): void {
    const hass = this.hass;
    if (!hass || this.disconnected) return;
    const action = target.dataset.press;
    if (action === "off" && this.lightsOn.length) {
      const ids = this.lightsOn;
      const lightList = snapshot(this.source ?? hass, ids);
      this.lightsOn = [];
      this.optimistic = { add: [], remove: new Set(ids) };
      this.undo = { lights: lightList, armedAt: Date.now() + UNDO_ARM_MS };
      window.clearTimeout(this.undoTimer);
      this.undoTimer = window.setTimeout(() => this.endUndo(), UNDO_MS);
      window.setTimeout(() => this.requestUpdate(), UNDO_ARM_MS);
      this.command((h) => ids.every((id) => h.states[id]?.state !== "on"), () => hass.callService("light", "turn_off", {}, { entity_id: ids }));
      return;
    }
    if (action === "undo" && this.undo && Date.now() >= this.undo.armedAt) {
      const lightList = this.undo.lights;
      const ids = lightList.map((l) => l.entity_id);
      this.lightsOn = ids;
      this.optimistic = { add: ids, remove: new Set() };
      this.endUndo();
      this.command(
        (h) => ids.every((id) => h.states[id]?.state === "on"),
        () => Promise.all(restoreCalls(lightList).map((call) => hass.callService("light", "turn_on", call.data, { entity_id: call.entity_id }))),
      );
      return;
    }
    if (action?.startsWith("scene:")) {
      const id = action.slice(6);
      if (!(this.config.hold_scenes ?? []).includes(id)) this.runScene(id);
      return;
    }
    if (action?.startsWith("mode:") && this.config.mode && !this.modePending && hass.states[this.config.mode]?.state !== "unavailable") {
      const option = action.slice(5);
      const id = this.config.mode;
      const fail = () => {
        if (!this.modePending) return;
        window.clearTimeout(this.modePending.timer);
        this.modePending = undefined;
        this.modeFailed = { option, until: Date.now() + 4000 };
        window.setTimeout(() => this.requestUpdate(), 4000);
        this.requestUpdate();
      };
      this.modePending = { option, timer: window.setTimeout(fail, 5000) };
      this.modeFailed = undefined;
      this.requestUpdate();
      hass.callService("input_select", "select_option", { option }, { entity_id: id }).catch(fail);
    }
  }

  private endUndo(): void {
    window.clearTimeout(this.undoTimer);
    this.undo = undefined;
    this.requestUpdate();
  }

  private value(hass: HomeAssistant, id: string | undefined, glyph: IconName) {
    const s = id ? hass.states[id] : undefined;
    if (!s || s.state === "unavailable") return nothing;
    if (domainOf(s.entity_id) === "weather") {
      const temp = s.attributes.temperature;
      if (typeof temp !== "number") return nothing;
      const text = formats.attribute(hass, s.entity_id, "temperature") ?? `${numberFormat(hass.locale.language).format(temp)} ${String(s.attributes.temperature_unit ?? hass.config?.unit_system?.temperature ?? "°C")}`;
      const weatherIcon = WEATHER_ICONS[s.state] ?? "cloudsun";
      return html`<div class="v${weatherIcon === "sun" || weatherIcon === "cloudsun" ? " sun" : ""}">${icon(weatherIcon, 18)}<span>${text}</span></div>`;
    }
    return html`<div class="v">${icon(glyph, 18)}<span>${formats.state(hass, s.entity_id)}</span></div>`;
  }

  private statusSlot(hass: HomeAssistant) {
    const lang = hass.locale.language;
    const source = this.source ?? hass;
    if (this.showsOffline) return html`<div class="badge warn">${icon("unlink")}</div><div class="tx"><div>${t(lang, "connecting_short")}</div><div>${t(lang, "to_home_assistant")}</div></div>`;
    const openNames = this.open.filter((id) => source.states[id]).map((id) => entityName(source, source.states[id]));
    if (this.undo) {
      const armed = Date.now() >= this.undo.armedAt;
      const ids = this.undo.lights.map((l) => l.entity_id);
      return html`<div class="badge">${icon("check")}</div><div class="tx"><div>${t(lang, "turned_off")}</div><div>${lights(lang, ids.length)} · ${this.rooms(source, ids)}</div></div>
        <button class="pill" data-press="undo" ?disabled=${!armed}>${icon("undo", 18)}${t(lang, "undo")}</button>`;
    }
    if (this.lightsOn.length) {
      const rooms = this.rooms(source, this.lightsOn);
      const second = this.failed
        ? html`<div class="warn">${t(lang, "not_responding")}</div>`
        : openNames.length
          ? html`<div><span class="warn">${openNames.join(", ")}</span>${rooms ? ` · ${rooms}` : ""}</div>`
          : html`<div>${rooms}</div>`;
      return html`<div class="num">${this.lightsOn.length}</div><div class="tx"><div>${lightsOn(lang, this.lightsOn.length)}</div>${second}</div>
        <button class="pill" data-press="off">${t(lang, "turn_off")}</button>`;
    }
    if (openNames.length) {
      const first = source.states[this.open[0]];
      const state = formats.state(source, first.entity_id);
      return html`<div class="badge warn">${icon(openIcon(first))}</div><div class="tx"><div class="warn">${openNames[0]}</div><div>${state}${openNames.length > 1 ? ` · ${openNames.slice(1).join(", ")}` : ""}</div></div>`;
    }
    return html`<div class="badge">${icon("check")}</div><div class="tx"><div>${t(lang, "all_lights_off")}</div><div></div></div>`;
  }

  private rooms(hass: HomeAssistant, ids: string[]): string {
    const names = [...new Set(ids.map((id) => areaOf(hass, id)).filter((a): a is string => !!a).map((a) => hass.areas[a]?.name ?? a))];
    return names.join(", ");
  }

  private scenes(hass: HomeAssistant) {
    const lang = hass.locale.language;
    const mode = this.config.mode ? hass.states[this.config.mode] : undefined;
    if (mode) {
      const options = ((mode.attributes.options as string[] | undefined) ?? []).slice(0, 4);
      const shown = this.modePending?.option ?? mode.state;
      const failedOption = this.modeFailed && this.modeFailed.until > Date.now() ? this.modeFailed.option : undefined;
      const dim = this.showsOffline || mode.state === "unavailable";
      return options.map((option) => {
        const current = shown === option;
        const failed = failedOption === option;
        return html`<div class="scene${current ? " current" : ""}${failed ? " failed" : ""}${dim ? " dim" : ""}${current && this.modePending ? " pending" : ""}" data-press=${`mode:${option}`}>${icon(failed ? "alert" : "sparkle")}<span>${option}</span></div>`;
      });
    }
    const now = Date.now();
    return (this.config.scenes ?? [])
      .filter((id) => hass.states[id])
      .slice(0, 4)
      .map((id) => {
        const isDone = (this.done.get(id) ?? 0) > now;
        const failed = (this.failedScene.get(id) ?? 0) > now;
        const hinted = (this.hint.get(id) ?? 0) > now;
        const held = (this.config.hold_scenes ?? []).includes(id);
        const userIcon = hass.entities[id]?.icon ?? (hass.states[id].attributes.icon as string | undefined);
        const glyph = isDone ? icon("check") : failed ? icon("alert") : userIcon ? html`<ha-icon .icon=${userIcon} style="--mdc-icon-size: 22px; width: 22px; height: 22px; display: block"></ha-icon>` : icon("sparkle");
        const label = hinted ? t(lang, "hold") : entityName(hass, hass.states[id]);
        const running = this.running.has(id);
        const dim = this.showsOffline || hass.states[id].state === "unavailable";
        return html`<div class="scene${isDone ? " done" : ""}${failed ? " failed" : ""}${dim ? " dim" : ""}${running ? " pending" : ""}" data-press=${`scene:${id}`} data-hold=${held ? id : nothing}>${glyph}<span>${label}</span>${held ? html`<i class="bar"></i>` : nothing}</div>`;
      });
  }

  private clock(hass: HomeAssistant) {
    const { time, period, periodFirst } = formatTimeParts(hass);
    if (!period) return time;
    this.clockKey = `${time.length}|${period}`;
    const tight = this.periodFit?.key === this.clockKey && this.periodFit.tight ? " tight" : "";
    return periodFirst ? html`<small class=${`first${tight}`}>${period}</small>${time}` : html`${time}<small class=${tight.trim()}>${period}</small>`;
  }

  protected firstUpdated(): void {
    const measureAgain = () => {
      this.periodFit = undefined;
      this.requestUpdate();
    };
    void document.fonts?.load(`300 88px "${FONT_FAMILY}"`).then(measureAgain, measureAgain);
  }

  protected updated(): void {
    const clock = this.renderRoot.querySelector<HTMLElement>(".clock");
    if (!clock?.querySelector("small") || !clock.clientWidth || this.periodFit?.key === this.clockKey) return;
    const tight = clock.scrollWidth > clock.clientWidth;
    this.periodFit = { key: this.clockKey, tight };
    if (tight) this.requestUpdate();
  }

  render() {
    const hass = this.hass;
    if (!hass || !this.config) return nothing;
    return html`
      <div class="clock">${this.clock(hass)}</div>
      <div class="date">${formatDate(hass)}</div>
      <div class="vals">${this.value(hass, this.config.weather, "cloudsun")}${this.value(hass, this.config.temperature, "thermo")}${this.value(hass, this.config.humidity, "drop")}</div>
      <div class="slot">${this.statusSlot(hass)}</div>
      <div class="scenes">${this.scenes(hass)}</div>
    `;
  }
}
