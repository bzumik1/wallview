import { html, nothing, type TemplateResult } from "lit";
import { domainOf, type HassEntity, type HomeAssistant } from "../hass";
import { t } from "../i18n";
import { icon, type IconName } from "../icons";
import { entityName, isStrip } from "../names";
import type { CardConfig } from "../strategy";
import { tileStyles, tokens } from "../tokens";
import { WallViewCard } from "./base";

export interface TileConfig extends CardConfig {
  entity: string;
  name?: string;
}

export type TileKind = "toggle" | "blinds" | "door" | "media" | "climate" | "lock" | "run" | "details" | "readonly";

const TOGGLE = new Set(["light", "switch", "fan", "input_boolean"]);
const DOOR_CLASSES = new Set(["garage", "gate", "door"]);
const OFF_STATES = new Set(["off", "closed", "idle", "standby", "paused", "unavailable", "unknown"]);
const DONE_SHOWN_MS = 1500;

export const tileKind = (stateObj: HassEntity): TileKind => {
  const domain = domainOf(stateObj.entity_id);
  if (TOGGLE.has(domain)) return "toggle";
  if (domain === "cover") return DOOR_CLASSES.has(String(stateObj.attributes.device_class ?? "")) ? "door" : "blinds";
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

const percent = (hass: HomeAssistant, value: number): string =>
  `${new Intl.NumberFormat(hass.locale?.language ?? "en", { maximumFractionDigits: 0 }).format(value)} %`;

const domainIcon = (hass: HomeAssistant, stateObj: HassEntity): IconName => {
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
      return DOOR_CLASSES.has(deviceClass) ? "garage" : "blinds";
    case "climate":
    case "water_heater":
      return "thermo";
    case "media_player":
      return stateObj.state === "playing" ? "pause" : "play";
    case "lock":
      return "lock";
    case "scene":
    case "script":
      return "home";
    case "sensor":
      return deviceClass === "humidity" ? "drop" : deviceClass === "temperature" ? "thermo" : "gear";
    default:
      return "gear";
  }
};

export class WallViewTile extends WallViewCard<TileConfig> {
  static styles = [tokens, tileStyles];
  private doneUntil = 0;

  static getStubConfig(hass: HomeAssistant): TileConfig {
    return { type: "custom:wallview-tile", entity: Object.keys(hass.states).find((id) => domainOf(id) === "light") ?? "" };
  }

  static getConfigForm() {
    return { schema: [{ name: "entity", required: true, selector: { entity: {} } }, { name: "name", selector: { text: {} } }] };
  }

  entities(): readonly string[] {
    return [this.config.entity];
  }

  protected validate(config: TileConfig): void {
    if (!config.entity || typeof config.entity !== "string") throw new Error("entity is required");
  }

  private get stateObj(): HassEntity | undefined {
    return this.hass?.states[this.config?.entity];
  }

  protected onTap(target: HTMLElement): void {
    const stateObj = this.stateObj;
    const hass = this.hass;
    if (!stateObj || !hass) return;
    const action = target.dataset.press;
    const id = stateObj.entity_id;
    const domain = domainOf(id);
    if (action === "more") return this.openDetails();
    if (action === "open" || action === "close" || action === "stop") {
      const service = action === "stop" ? "stop_cover" : `${action}_cover`;
      this.command([id], () => true, () => hass.callService("cover", service, {}, { entity_id: id }));
      return;
    }
    switch (tileKind(stateObj)) {
      case "toggle": {
        const on = !OFF_STATES.has(stateObj.state);
        this.command([id], (h) => (h.states[id]?.state === "off") === on, () => hass.callService(domain, on ? "turn_off" : "turn_on", {}, { entity_id: id }));
        return;
      }
      case "media": {
        const playing = stateObj.state === "playing";
        this.command([id], (h) => (h.states[id]?.state === "playing") !== playing, () => hass.callService("media_player", "media_play_pause", {}, { entity_id: id }));
        return;
      }
      case "run":
        this.doneUntil = Date.now() + DONE_SHOWN_MS;
        window.setTimeout(() => this.requestUpdate(), DONE_SHOWN_MS);
        hass.callService(domain, domain === "button" ? "press" : "turn_on", {}, { entity_id: id });
        this.requestUpdate();
        return;
      case "readonly":
        return;
      default:
        this.openDetails();
    }
  }

  private value(hass: HomeAssistant, stateObj: HassEntity, kind: TileKind): TemplateResult {
    const lang = hass.locale?.language;
    if (stateObj.state === "unavailable") return html`<div class="val txt">${t(lang, "unavailable")}</div>`;
    if (this.failed) return html`<div class="val warn">${icon("alert", 18)}${t(lang, "not_responding")}</div>`;
    const pending = this.pending ? " pending" : "";
    if (kind === "toggle" && domainOf(stateObj.entity_id) === "light" && stateObj.state === "on" && typeof stateObj.attributes.brightness === "number") {
      return html`<div class="val${pending}">${percent(hass, (stateObj.attributes.brightness / 255) * 100)}</div>`;
    }
    if (kind === "climate") {
      const current = stateObj.attributes.current_temperature;
      const target = stateObj.attributes.temperature;
      const format = (v: unknown, min: number) => `${new Intl.NumberFormat(lang ?? "en", { minimumFractionDigits: min, maximumFractionDigits: 1 }).format(Number(v))}°`;
      if (typeof current === "number") return html`<div class="val">${format(current, 1)}${typeof target === "number" ? html` <small>→ ${format(target, 0)}</small>` : nothing}</div>`;
    }
    if (kind === "run") return Date.now() < this.doneUntil ? html`<div class="val txt" style="color: var(--wv-success)">${icon("check", 22)}</div>` : html`<div class="val txt">&nbsp;</div>`;
    const text = hass.formatEntityState ? hass.formatEntityState(stateObj) : stateObj.state;
    const numeric = /\d/.test(text) && kind !== "readonly";
    const bright = kind === "readonly" || kind === "door" || kind === "lock" || !OFF_STATES.has(stateObj.state);
    return html`<div class="val${numeric ? "" : " txt"}${bright && !numeric ? " bright" : ""}${pending}">${text}</div>`;
  }

  private tone(stateObj: HassEntity, kind: TileKind): string {
    if (stateObj.state === "unavailable") return "unavailable";
    if (kind === "readonly") return "flat";
    if (kind === "run" && Date.now() < this.doneUntil) return "ok";
    const domain = domainOf(stateObj.entity_id);
    const on = !OFF_STATES.has(stateObj.state);
    if (!on) return "";
    if (domain === "light") return "warm";
    if (domain === "media_player") return "media";
    if (kind === "climate") return stateObj.attributes.hvac_action === "heating" || stateObj.state === "heat" ? "heat" : "blue";
    if (domain === "cover" || domain === "fan" || domain === "switch") return "blue";
    return "";
  }

  render() {
    const hass = this.hass;
    const stateObj = this.stateObj;
    if (!hass || !this.config) return nothing;
    if (!stateObj) return html`<div class="tile flat unavailable"><div class="ico">${icon("offc")}</div><div class="name">${this.config.entity}</div></div>`;
    const kind = tileKind(stateObj);
    const unavailable = stateObj.state === "unavailable" || this.disconnected;
    const name = this.config.name ?? entityName(hass, stateObj, this.areaName);
    const userIcon = hass.entities[stateObj.entity_id]?.icon;
    const glyph = userIcon ? html`<ha-icon .icon=${userIcon} style="--mdc-icon-size: 22px; width: 22px; height: 22px"></ha-icon>` : icon(domainIcon(hass, stateObj));
    const bodyAction = kind === "readonly" ? nothing : "body";
    const more = (kind === "toggle" || kind === "media") && hasDetails(stateObj) && !unavailable;
    if (kind === "blinds") {
      const opening = stateObj.state === "opening";
      const closing = stateObj.state === "closing";
      const position = stateObj.attributes.current_position;
      const lang = hass.locale?.language;
      const label = closing ? t(lang, "closing") : opening ? t(lang, "opening") : hass.formatEntityState ? hass.formatEntityState(stateObj) : stateObj.state;
      const line = typeof position === "number" ? `${label} · ${percent(hass, position)}` : label;
      return html`<div class="tile ${this.tone(stateObj, kind)}" data-press=${unavailable ? nothing : "body"} data-long>
        <div class="hd">${icon("blinds", 18)}<div class="name">${name}</div></div>
        <div class="l2">${this.failed ? t(lang, "not_responding") : line}</div>
        <div class="btns">
          <button data-press=${opening ? "stop" : "open"} class=${opening ? "stop" : ""} ?disabled=${unavailable} aria-label="open">${icon(opening ? "stopf" : "up", opening ? 18 : 22)}</button>
          <button data-press=${closing ? "stop" : "close"} class=${closing ? "stop" : ""} ?disabled=${unavailable} aria-label="close">${icon(closing ? "stopf" : "down", closing ? 18 : 22)}</button>
        </div>
      </div>`;
    }
    const media = kind === "media" && stateObj.state !== "off";
    return html`<div class="tile ${this.tone(stateObj, kind)}" data-press=${unavailable ? nothing : bodyAction} ?data-long=${more}>
      <div class="ico">${glyph}</div>
      ${more ? html`<div class="more" data-press="more"><span>${icon("more", 18)}</span></div>` : nothing}
      <div class="name">${name}</div>
      ${media
        ? html`<div class="l2">${String(stateObj.attributes.media_title ?? "")}</div><div class="l3">${String(stateObj.attributes.media_artist ?? "")}</div>`
        : this.value(hass, stateObj, kind)}
    </div>`;
  }
}
