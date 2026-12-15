import { html, nothing } from "lit";
import { domainOf, type HomeAssistant, isDoorCover } from "../hass";
import { t, type StringKey } from "../i18n";
import { icon } from "../icons";
import { isStrip } from "../names";
import type { CardConfig } from "../strategy";
import { tileStyles, tokens } from "../tokens";
import { WallViewCard } from "./base";

export interface GroupConfig extends CardConfig {
  entities: string[];
  kind?: "other_lights" | "blinds";
  name?: string;
}

const LIT = (state: string | undefined): boolean => state === "on";
const OPEN = (state: string | undefined): boolean => state === "open" || state === "opening" || state === "closing";

const HELD_DOMAINS = new Set(["scene", "script", "lock", "alarm_control_panel"]);

export const groupMembers = (hass: HomeAssistant, entities: readonly string[]): string[] => {
  const domain = domainOf(entities[0] ?? "");
  return entities.filter((id) => domainOf(id) === domain && hass.states[id] && !isDoorCover(hass.states[id]));
};

export const groupTargets = (hass: HomeAssistant, entities: string[]): { service: "turn_on" | "turn_off"; targets: string[] } => {
  const present = entities.filter((id) => hass.states[id] && hass.states[id].state !== "unavailable");
  if (present.some((id) => LIT(hass.states[id].state))) return { service: "turn_off", targets: present.filter((id) => LIT(hass.states[id].state)) };
  const main = present.filter((id) => !isStrip(hass, id));
  return { service: "turn_on", targets: main.length ? main : present };
};

const MOVING = (state: string | undefined): boolean => state === "opening" || state === "closing";

export const coversDone = (action: string, states: (string | undefined)[]): boolean => {
  if (action === "stop") return !states.some(MOVING);
  const moving = action === "open" ? "opening" : "closing";
  const end = action === "open" ? "open" : "closed";
  return states.some((s) => s === moving) || states.every((s) => s === end);
};

export class WallViewGroup extends WallViewCard<GroupConfig, number | string> {
  static styles = [tokens, tileStyles];

  static getStubConfig(hass: HomeAssistant): GroupConfig {
    const ids = Object.keys(hass.states).filter((id) => !HELD_DOMAINS.has(domainOf(id)));
    const lights = ids.filter((id) => domainOf(id) === "light");
    return { type: "custom:wallview-group", entities: (lights.length ? lights : ids).slice(0, 3) };
  }

  static getConfigForm() {
    return {
      schema: [
        { name: "entities", required: true, selector: { entity: { multiple: true } } },
        { name: "name", selector: { text: {} } },
      ],
    };
  }

  entities(): readonly string[] {
    return this.config.entities;
  }

  protected validate(config: GroupConfig): void {
    if (!Array.isArray(config.entities) || !config.entities.length) throw new Error("entities are required");
    if (HELD_DOMAINS.has(domainOf(config.entities[0]))) throw new Error("unsupported entities");
  }

  private get blinds(): boolean {
    return domainOf(this.config.entities[0]) === "cover";
  }

  protected onTap(target: HTMLElement): void {
    const hass = this.hass;
    if (!hass) return;
    const action = target.dataset.press;
    const members = groupMembers(hass, this.config.entities);
    const ids = members.filter((id) => hass.states[id].state !== "unavailable");
    if (this.blinds) {
      if (action === "open" || action === "close" || action === "stop") {
        if (!ids.length) return;
        const service = action === "stop" ? "stop_cover" : `${action}_cover`;
        const shown = action === "stop" ? "idle" : action === "open" ? "opening" : "closing";
        this.command((h) => coversDone(action, ids.map((id) => h.states[id]?.state)), () => hass.callService("cover", service, {}, { entity_id: ids }), shown);
        return;
      }
      return this.openDetails();
    }
    if (action === "more") return this.openDetails();
    const { service, targets } = groupTargets(hass, members);
    if (!targets.length) return;
    const wantOn = service === "turn_on";
    const shown = ids.filter((id) => LIT(hass.states[id].state)).length + (wantOn ? targets.length : -targets.length);
    this.command((h) => targets.every((id) => LIT(h.states[id]?.state) === wantOn), () => hass.callService(domainOf(targets[0]), service, {}, { entity_id: targets }), shown);
  }

  private blindsTile(hass: HomeAssistant, name: string) {
    const lang = hass.locale?.language;
    const states = groupMembers(hass, this.config.entities).map((id) => hass.states[id].state);
    const inactive = this.showsOffline || !states.some((s) => s !== "unavailable");
    const open = states.filter(OPEN).length;
    const shown = typeof this.pending?.shown === "string" ? this.pending.shown : undefined;
    const opening = shown ? shown === "opening" : states.includes("opening");
    const closing = shown ? shown === "closing" : states.includes("closing");
    const text = closing ? t(lang, "closing") : opening ? t(lang, "opening") : `${t(lang, open ? "open_count" : "closed_all")}${open ? ` ${open} / ${states.length}` : ""}`;
    const line = this.failed
      ? html`<div class="l2 warn">${icon("alert", 16)}${t(lang, "not_responding")}</div>`
      : html`<div class="l2${this.pending ? " pending" : ""}">${text}</div>`;
    return html`<div class="tile ${open ? "blue" : ""}" data-press=${this.disconnected ? nothing : "body"} data-long>
      <div class="hd">${icon("blinds", 18)}<div class="name">${name}</div></div>
      ${line}
      <div class="btns">
        <button data-press=${opening ? "stop" : "open"} class=${opening ? "stop" : ""} ?disabled=${inactive || !this.stopArmed("open", opening)} aria-label="open">${icon(opening ? "stopf" : "up", opening ? 18 : 22)}</button>
        <button data-press=${closing ? "stop" : "close"} class=${closing ? "stop" : ""} ?disabled=${inactive || !this.stopArmed("close", closing)} aria-label="close">${icon(closing ? "stopf" : "down", closing ? 18 : 22)}</button>
      </div>
    </div>`;
  }

  updated(): void {
    this.toggleAttribute("compact", this.compact);
  }

  render() {
    const hass = this.hass;
    if (!hass || !this.config) return nothing;
    const lang = hass.locale?.language;
    const name = this.config.name ?? t(lang, (this.config.kind ?? (this.blinds ? "blinds" : "other_lights")) as StringKey);
    if (this.blinds && !this.compact) return this.blindsTile(hass, name);
    const members = groupMembers(hass, this.config.entities);
    const on = typeof this.pending?.shown === "number" ? this.pending.shown : members.filter((id) => LIT(hass.states[id].state)).length;
    const tone = on > 0 ? (this.blinds ? "blue" : "warm") : "";
    const pending = this.pending ? " pending" : "";
    const value = this.failed
      ? html`<div class="val warn">${icon("alert", 18)}${t(lang, "not_responding")}</div>`
      : on > 0
        ? html`<div class="val${pending}">${on} ${t(lang, "tile_on")}<small> / ${members.length}</small></div>`
        : html`<div class="val txt${pending}">${t(lang, "off")}</div>`;
    if (this.compact) {
      return html`<div class="tile compact ${tone}" data-press=${this.disconnected ? nothing : "body"} data-long>
        <div class="ico">${icon(this.blinds ? "blinds" : "bulbs", 18)}</div><div class="txt"><div class="name">${name}</div>${value}</div>
      </div>`;
    }
    return html`<div class="tile ${tone}" data-press=${this.disconnected ? nothing : "body"} data-long>
      <div class="ico">${icon("bulbs")}</div>
      <div class="more" data-press="more"><span>${icon("more", 18)}</span></div>
      <div class="name">${name}</div>
      ${value}
    </div>`;
  }
}
