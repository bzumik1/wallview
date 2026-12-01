import { html, nothing } from "lit";
import { domainOf, type HomeAssistant } from "../hass";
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

const ON = (state: string | undefined): boolean => state === "on" || state === "open" || state === "opening";

export const groupTargets = (hass: HomeAssistant, entities: string[]): { service: "turn_on" | "turn_off"; targets: string[] } => {
  const present = entities.filter((id) => hass.states[id] && hass.states[id].state !== "unavailable");
  if (present.some((id) => ON(hass.states[id].state))) return { service: "turn_off", targets: present.filter((id) => ON(hass.states[id].state)) };
  const main = present.filter((id) => !isStrip(hass, id));
  return { service: "turn_on", targets: main.length ? main : present };
};

export class WallViewGroup extends WallViewCard<GroupConfig> {
  static styles = [tokens, tileStyles];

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
  }

  protected onTap(target: HTMLElement): void {
    const hass = this.hass;
    if (!hass) return;
    if (target.dataset.press === "more") return this.openDetails();
    const domain = domainOf(this.config.entities[0]);
    if (domain === "cover") return this.openDetails();
    const { service, targets } = groupTargets(hass, this.config.entities);
    if (!targets.length) return;
    const wantOn = service === "turn_on";
    this.command(targets, (h) => targets.every((id) => ON(h.states[id]?.state) === wantOn), () => hass.callService(domain, service, {}, { entity_id: targets }));
  }

  render() {
    const hass = this.hass;
    if (!hass || !this.config) return nothing;
    const lang = hass.locale?.language;
    const members = this.config.entities.filter((id) => hass.states[id]);
    const on = members.filter((id) => ON(hass.states[id].state)).length;
    const blinds = domainOf(this.config.entities[0]) === "cover";
    const name = this.config.name ?? t(lang, (this.config.kind ?? (blinds ? "blinds" : "other_lights")) as StringKey);
    const tone = on ? (blinds ? "blue" : "warm") : "";
    const value = this.failed
      ? html`<div class="val warn">${icon("alert", 18)}${t(lang, "not_responding")}</div>`
      : on
        ? html`<div class="val${this.pending ? " pending" : ""}">${on} ${t(lang, "lights_on_short")} <small>${t(lang, "of")} ${members.length}</small></div>`
        : html`<div class="val txt${this.pending ? " pending" : ""}">${t(lang, "off")}</div>`;
    return html`<div class="tile ${tone}" data-press=${this.disconnected ? nothing : "body"} data-long>
      <div class="ico">${icon(blinds ? "blinds" : "bulbs")}</div>
      <div class="more" data-press="more"><span>${icon("more", 18)}</span></div>
      <div class="name">${name}</div>
      ${value}
    </div>`;
  }
}
