import { html, nothing, type TemplateResult } from "lit";
import { degrees, percent } from "../fmt";
import { domainOf, type HassEntity, type HomeAssistant, isDoorCover } from "../hass";
import { t } from "../i18n";
import { icon, type IconName } from "../icons";
import { entityName, isStrip } from "../names";
import { type HoldClaim, HoldController, SCENE_HOLD_MS } from "../press";
import type { CardConfig } from "../strategy";
import { holdBar, tileStyles, tokens } from "../tokens";
import { FormatCache } from "../updates";
import { WallViewCard } from "./base";

export interface TileConfig extends CardConfig {
  entity: string;
  name?: string;
  hold?: boolean;
}

export type TileKind = "toggle" | "blinds" | "door" | "media" | "climate" | "lock" | "run" | "details" | "readonly";

const TOGGLE = new Set(["light", "switch", "fan", "input_boolean"]);
const OFF_STATES = new Set(["off", "closed", "idle", "standby", "paused", "unavailable", "unknown"]);
const MEDIA_TURN_ON = 128;
const MEDIA_PAUSE = 1;
const MEDIA_STOP = 4096;
const MEDIA_PLAY = 16384;
const DONE_SHOWN_MS = 1500;
const formats = new FormatCache();

export const tileKind = (stateObj: HassEntity): TileKind => {
  const domain = domainOf(stateObj.entity_id);
  if (TOGGLE.has(domain)) return "toggle";
  if (domain === "cover") return isDoorCover(stateObj) ? "door" : "blinds";
  if (domain === "media_player") return "media";
  if (domain === "climate" || domain === "water_heater") return "climate";
  if (domain === "lock" || domain === "alarm_control_panel") return "lock";
  if (domain === "scene" || domain === "script" || domain === "button") return "run";
  if (domain === "valve" || domain === "vacuum") return "details";
  return "readonly";
};

export const hasDetails = (stateObj: HassEntity): boolean => {
  const domain = domainOf(stateObj.entity_id);
  if (domain === "light") {
    const modes = (stateObj.attributes.supported_color_modes as string[] | undefined) ?? [];
    return modes.some((mode) => mode !== "onoff");
  }
  if (domain === "fan") return typeof stateObj.attributes.percentage === "number";
  return domain === "media_player";
};

export const isOn = (state: string): boolean => !OFF_STATES.has(state);

const domainIcon = (hass: HomeAssistant, stateObj: HassEntity, state: string): IconName => {
  if (state === "unavailable") return "offc";
  const domain = domainOf(stateObj.entity_id);
  const deviceClass = String(stateObj.attributes.device_class ?? "");
  switch (domain) {
    case "light":
      return isStrip(hass, stateObj.entity_id) ? "strip" : "bulb";
    case "switch":
    case "input_boolean":
      return "plug";
    case "fan":
      return "fan";
    case "cover":
      return isDoorCover(stateObj) ? "garage" : "blinds";
    case "climate":
    case "water_heater":
      return "thermo";
    case "media_player":
    {
      const features = Number(stateObj.attributes.supported_features ?? 0);
      if (state === "off") return features & MEDIA_TURN_ON ? "power" : "tv";
      if (state !== "playing") return features & MEDIA_PLAY ? "play" : "tv";
      return features & MEDIA_PAUSE ? "pause" : features & MEDIA_STOP ? "stopf" : "tv";
    }
    case "lock":
      return state === "locked" ? "lock" : "unlock";
    case "scene":
    case "script":
    case "button":
      return "sparkle";
    case "binary_sensor":
      return deviceClass === "window" ? "window" : deviceClass === "door" || deviceClass === "garage_door" ? "door" : "gear";
    case "sensor":
      return deviceClass === "humidity" ? "drop" : deviceClass === "temperature" ? "thermo" : "gear";
    default:
      return "gear";
  }
};

export class WallViewTile extends WallViewCard<TileConfig> {
  static styles = [tokens, tileStyles, holdBar];
  #doneUntil = 0;
  #hintUntil = 0;
  #feedbackTimer = 0;
  #running = 0;
  #hold = new HoldController(this, {
    claim: (target) => this.#holdClaim(target),
    done: (_, claim) => this.#run(claim.action),
    released: () => this.#showHint(),
  });

  static getStubConfig(hass: HomeAssistant): TileConfig {
    const ids = Object.keys(hass.states);
    return { type: "custom:wallview-tile", entity: ids.find((id) => domainOf(id) === "light") ?? ids[0] ?? "sun.sun" };
  }

  static getConfigForm() {
    return { schema: [{ name: "entity", required: true, selector: { entity: {} } }, { name: "name", selector: { text: {} } }, { name: "hold", selector: { boolean: {} } }] };
  }

  entities(): readonly string[] {
    return [this.config.entity];
  }

  connectedCallback(): void {
    super.connectedCallback();
    this.#hold.attach();
    this.requestUpdate();
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.#hold.detach();
    this.#forget();
  }

  setConfig(config: TileConfig): void {
    if (this.config && this.config.entity !== config.entity) this.#forget();
    super.setConfig(config);
  }

  #forget(): void {
    window.clearTimeout(this.#running);
    window.clearTimeout(this.#feedbackTimer);
    this.#running = 0;
    this.#clearFeedback();
  }

  #clearFeedback(): void {
    this.#doneUntil = this.#hintUntil = this.failedUntil = 0;
  }

  #expireIn(ms: number): void {
    window.clearTimeout(this.#feedbackTimer);
    this.#feedbackTimer = window.setTimeout(() => this.requestUpdate(), ms);
    this.requestUpdate();
  }

  setActive(active: boolean): void {
    super.setActive(active);
    if (!active) this.#hold.cancel();
  }

  protected validate(config: TileConfig): void {
    if (!config.entity || typeof config.entity !== "string") throw new Error("entity is required");
  }

  set hass(hass: HomeAssistant | undefined) {
    super.hass = hass;
    if (!this.#stateObj) this.#forget();
  }

  get hass(): HomeAssistant | undefined {
    return super.hass;
  }

  #pressKey = (): string => {
    const s = this.#stateObj;
    if (!s) return "";
    const kind = tileKind(s);
    const shown = this.pending?.shown ?? s.state;
    const state = kind === "toggle" && s.state !== "unavailable" ? shown : s.state;
    return [s.entity_id, kind, state, shown, s.attributes.supported_features, hasDetails(s), this.compact, this.#holds].join("|");
  };

  get #stateObj(): HassEntity | undefined {
    return this.hass?.states[this.config?.entity];
  }

  protected onTap(target: HTMLElement): void {
    const stateObj = this.#stateObj;
    const hass = this.hass;
    if (!stateObj || !hass) return;
    const action = target.dataset.press;
    const id = stateObj.entity_id;
    const domain = domainOf(id);
    if (action === "more") return this.openDetails();
    if (action === "open" || action === "close" || action === "stop") {
      const service = action === "stop" ? "stop_cover" : `${action}_cover`;
      const moving = action === "open" ? "opening" : "closing";
      const done = (h: HomeAssistant) => {
        const s = h.states[id]?.state;
        return action === "stop" ? s !== "opening" && s !== "closing" : s === moving || s === (action === "open" ? "open" : "closed");
      };
      this.command(done, () => hass.callService("cover", service, {}, { entity_id: id }), action === "stop" ? stateObj.state : moving);
      return;
    }
    switch (tileKind(stateObj)) {
      case "toggle": {
        const on = isOn(this.pending?.shown ?? stateObj.state);
        const next = on ? "off" : "on";
        this.command((h) => h.states[id]?.state === next, () => hass.callService(domain, on ? "turn_off" : "turn_on", {}, { entity_id: id }), next);
        return;
      }
      case "media": {
        if (stateObj.state === "off") {
          if (Number(stateObj.attributes.supported_features ?? 0) & MEDIA_TURN_ON) this.command((h) => h.states[id]?.state !== "off", () => hass.callService("media_player", "turn_on", {}, { entity_id: id }), "on");
          else this.openDetails();
          return;
        }
        const playing = (this.pending?.shown ?? stateObj.state) === "playing";
        const next = playing ? "paused" : "playing";
        const features = Number(stateObj.attributes.supported_features ?? 0);
        if (!(features & (playing ? MEDIA_PAUSE | MEDIA_STOP : MEDIA_PLAY))) {
          this.openDetails();
          return;
        }
        const service = !playing ? "media_play" : features & MEDIA_PAUSE ? "media_pause" : "media_stop";
        this.command((h) => (h.states[id]?.state === "playing") === !playing, () => hass.callService("media_player", service, {}, { entity_id: id }), next);
        return;
      }
      case "run":
        if (!this.config.hold) this.#run();
        return;
      case "readonly":
        return;
      default:
        this.openDetails();
    }
  }

  get #holds(): boolean {
    return !!this.config.hold && !!this.#stateObj && tileKind(this.#stateObj) === "run";
  }

  #holdClaim(target: HTMLElement): HoldClaim | undefined {
    const stateObj = this.#stateObj;
    if (!this.#holds || !stateObj || this.disconnected || this.#running || stateObj.state === "unavailable" || target.dataset.hold !== stateObj.entity_id || !this.#hold.matches(stateObj)) return undefined;
    return { key: `${stateObj.entity_id}|${stateObj.state}`, action: stateObj.entity_id, ms: SCENE_HOLD_MS };
  }

  #showHint(): void {
    this.#clearFeedback();
    this.#hintUntil = Date.now() + DONE_SHOWN_MS;
    this.#expireIn(DONE_SHOWN_MS);
  }

  #run(expected?: string): void {
    const hass = this.hass;
    const stateObj = this.#stateObj;
    if (!hass || !stateObj || (expected && expected !== stateObj.entity_id) || this.disconnected || this.#running) return;
    const id = stateObj.entity_id;
    const domain = domainOf(id);
    const finish = (ok: boolean) => {
      if (this.#running !== timer) return;
      window.clearTimeout(timer);
      this.#running = 0;
      const ms = ok ? DONE_SHOWN_MS : 4000;
      if (ok) this.#doneUntil = Date.now() + ms;
      else this.failedUntil = Date.now() + ms;
      this.#expireIn(ms);
    };
    const timer = window.setTimeout(() => finish(false), 5000);
    this.#running = timer;
    this.#clearFeedback();
    this.requestUpdate();
    hass
      .callService(domain, domain === "button" ? "press" : "turn_on", {}, { entity_id: id })
      .then(() => finish(true))
      .catch(() => finish(false));
  }

  private value(hass: HomeAssistant, stateObj: HassEntity, kind: TileKind, state: string): TemplateResult {
    const lang = hass.locale?.language;
    if (state === "unavailable") return html`<div class="val txt">${t(lang, "unavailable")}</div>`;
    if (this.failed) return html`<div class="val warn">${icon("alert", 18)}${t(lang, "not_responding")}</div>`;
    const pending = this.pending ? " pending" : "";
    if (kind === "run") {
      if (Date.now() < this.#doneUntil) return html`<div class="val txt" style="color: var(--wv-success)">${t(lang, "done")}</div>`;
      if (Date.now() < this.#hintUntil) return html`<div class="val txt">${t(lang, "hold")}</div>`;
      return html`<div class="val txt${this.#running ? " pending" : ""}">&nbsp;</div>`;
    }
    if (kind === "blinds" && typeof stateObj.attributes.current_position === "number") return html`<div class="val${pending}">${percent(hass, stateObj.attributes.current_position)}</div>`;
    if (kind === "climate" && typeof stateObj.attributes.current_temperature === "number") return html`<div class="val">${degrees(hass, stateObj.attributes.current_temperature, 1)}</div>`;
    if (this.pending && kind === "toggle") return html`<div class="val txt bright${pending}">${t(lang, isOn(state) ? "on" : "off")}</div>`;
    if (this.pending && kind === "media") {
      const expected = state === "on" || state === "off" ? t(lang, state) : hass.formatEntityState ? hass.formatEntityState(stateObj, state) : state;
      return html`<div class="val txt bright${pending}">${expected}</div>`;
    }
    if (kind === "toggle" && domainOf(stateObj.entity_id) === "light" && state === "on" && typeof stateObj.attributes.brightness === "number") {
      return html`<div class="val${pending}">${percent(hass, (stateObj.attributes.brightness / 255) * 100)}</div>`;
    }
    const text = formats.state(hass, stateObj.entity_id);
    const numeric = /\d/.test(text) && kind !== "readonly";
    const bright = kind === "readonly" || kind === "door" || kind === "lock" || isOn(state);
    return html`<div class="val${numeric ? "" : " txt"}${bright && !numeric ? " bright" : ""}${pending}">${text}</div>`;
  }

  private tone(stateObj: HassEntity, kind: TileKind, state: string): string {
    if (state === "unavailable") return "unavailable";
    if (kind === "readonly") return "flat";
    if (kind === "run" && Date.now() < this.#doneUntil) return "ok";
    const domain = domainOf(stateObj.entity_id);
    if (kind === "climate") {
      const action = stateObj.attributes.hvac_action;
      if (action !== undefined) return action === "heating" ? "heat" : action === "cooling" ? "blue" : "";
      return state === "heat" ? "heat" : state === "cool" ? "blue" : "";
    }
    if (!isOn(state)) return "";
    if (domain === "light") return "warm";
    if (domain === "media_player") return "media";
    if (domain === "cover" || domain === "fan" || domain === "switch" || domain === "input_boolean") return "blue";
    return "";
  }

  private blinds(hass: HomeAssistant, stateObj: HassEntity, name: string, state: string, unavailable: boolean) {
    const lang = hass.locale?.language;
    const opening = state === "opening";
    const closing = state === "closing";
    const position = stateObj.attributes.current_position;
    const label = closing ? t(lang, "closing") : opening ? t(lang, "opening") : formats.state(hass, stateObj.entity_id);
    const line = typeof position === "number" ? `${label} · ${percent(hass, position)}` : label;
    const status = this.failed
      ? html`<div class="l2 warn">${icon("alert", 16)}${t(lang, "not_responding")}</div>`
      : html`<div class="l2${this.pending ? " pending" : ""}">${state === "unavailable" ? t(lang, "unavailable") : line}</div>`;
    return html`<div class="tile ${this.tone(stateObj, "blinds", state)}" data-press=${unavailable ? nothing : "body"} data-long>
      <div class="hd">${icon(stateObj.state === "unavailable" ? "offc" : "blinds", 18)}<div class="name">${name}</div></div>
      ${status}
      <div class="btns">
        <button data-press=${opening ? "stop" : "open"} class=${opening ? "stop" : ""} ?disabled=${unavailable || !this.stopArmed("open", opening)} aria-label="open">${icon(opening ? "stopf" : "up", opening ? 18 : 22)}</button>
        <button data-press=${closing ? "stop" : "close"} class=${closing ? "stop" : ""} ?disabled=${unavailable || !this.stopArmed("close", closing)} aria-label="close">${icon(closing ? "stopf" : "down", closing ? 18 : 22)}</button>
      </div>
    </div>`;
  }

  updated(): void {
    this.press.bind(this.#pressKey);
    this.#hold.rendered(this.#stateObj);
    this.toggleAttribute("compact", this.compact);
  }

  render() {
    const hass = this.hass;
    const stateObj = this.#stateObj;
    if (!hass || !this.config) return nothing;
    if (!stateObj) return html`<div class="tile flat unavailable"><div class="ico">${icon("offc")}</div><div class="name">${this.config.entity}</div></div>`;
    const state = this.pending?.shown ?? stateObj.state;
    const kind = tileKind(stateObj);
    const unavailable = stateObj.state === "unavailable" || this.showsOffline;
    const name = this.config.name ?? entityName(hass, stateObj, this.areaName);
    if (kind === "blinds" && !this.compact) return this.blinds(hass, stateObj, name, state, unavailable);
    const userIcon = stateObj.state !== "unavailable" ? hass.entities[stateObj.entity_id]?.icon : undefined;
    const dormant = kind === "media" && stateObj.state === "off" && !(Number(stateObj.attributes.supported_features ?? 0) & MEDIA_TURN_ON);
    const glyph = userIcon
      ? html`<ha-icon .icon=${userIcon} style="--mdc-icon-size: 22px; width: 22px; height: 22px; display: block"></ha-icon>`
      : icon(kind === "run" && Date.now() < this.#doneUntil ? "check" : dormant ? "tv" : domainIcon(hass, stateObj, state));
    const body = kind === "readonly" || stateObj.state === "unavailable" ? nothing : this.compact && kind === "blinds" ? "more" : "body";
    const more = !this.compact && !dormant && (kind === "toggle" || kind === "media") && hasDetails(stateObj) && stateObj.state !== "unavailable";
    const media = kind === "media" && stateObj.state !== "off" && state !== "off" && !!stateObj.attributes.media_title;
    const target = kind === "climate" && typeof stateObj.attributes.temperature === "number" ? html`<span class="meta">→ ${degrees(hass, stateObj.attributes.temperature, 0)}</span>` : nothing;
    const lines = media
      ? html`<div class="l2${this.pending ? " pending" : ""}">${String(stateObj.attributes.media_title ?? "")}</div><div class="l3${this.pending ? " pending" : ""}">${String(stateObj.attributes.media_artist ?? "")}</div>`
      : this.value(hass, stateObj, kind, state);
    const held = this.#holds && stateObj.state !== "unavailable" ? stateObj.entity_id : nothing;
    const bar = held === nothing ? nothing : html`<i class="hbar"></i>`;
    if (this.compact) {
      return html`<div class="tile compact ${this.tone(stateObj, kind, state)}" data-press=${body} data-hold=${held} ?data-long=${more || kind === "blinds"}>
        <div class="ico">${glyph}</div><div class="txt"><div class="name">${name}</div>${lines}</div>${bar}
      </div>`;
    }
    return html`<div class="tile ${this.tone(stateObj, kind, state)}" data-press=${body} data-hold=${held} ?data-long=${more}>
      <div class="row"><div class="ico">${glyph}</div>${target}</div>
      ${more ? html`<div class="more" data-press="more"><span>${icon("more", 18)}</span></div>` : nothing}
      <div class="name">${name}</div>
      ${lines}${bar}
    </div>`;
  }
}
