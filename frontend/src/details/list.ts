import { css, html, nothing, type PropertyValues } from "lit";
import { percent } from "../fmt";
import { domainOf, type HomeAssistant } from "../hass";
import { t, type StringKey } from "../i18n";
import { icon } from "../icons";
import { entityName, isStrip } from "../names";
import { groupMembers } from "../cards/group";
import { hasDetails } from "../cards/tile";
import { FormatCache } from "../updates";
import { disabledOpacity } from "../tokens";
import { CONFIRM_MS, FAILED_SHOWN_MS, WallViewDetail, type DetailConfig } from "./shared";

export interface ListConfig extends DetailConfig {
  kind?: string;
}

export class WallViewListDetail extends WallViewDetail<ListConfig> {
  static styles = [
    ...WallViewDetail.styles,
    css`
      .list{position:absolute;left:0;right:0;top:56px;bottom:0;overflow-y:auto;overscroll-behavior:contain;scrollbar-width:none;touch-action:pan-y;will-change:transform}
      .list::-webkit-scrollbar{display:none}
      .r{position:relative;height:60px;display:flex;align-items:center;gap:12px;padding:0 0 0 14px;border-top:1px solid rgba(var(--wv-border-rgb),.6)}
      .r.unavailable{opacity:${disabledOpacity};pointer-events:none}
      .r.unavailable .pending{opacity:1}
      .r:first-child{border-top:none}
      .ico{width:36px;height:36px;border-radius:18px;display:grid;place-items:center;background:rgba(var(--wv-neutral-rgb),.14);color:var(--wv-text-2);flex:none}
      .r.on .ico{background:rgba(var(--wv-warm-rgb),.24);color:var(--wv-warm)}
      .r.blue .ico{background:rgba(var(--wv-primary-rgb),.24);color:var(--wv-primary-light)}
      .g{flex:1;min-width:0}
      .n{font-size:16px;font-weight:500;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
      .s{font-size:13px;color:var(--wv-text-2)}
      .r.on .s{color:var(--wv-warning-pale)}
      .r .s.warn{color:var(--wv-warning)}
      .mz{width:48px;height:60px;display:grid;place-items:center;color:var(--wv-text-2);flex:none;border-left:1px solid rgba(var(--wv-border-rgb),.6);position:relative}
      .mz.none{border-left-color:transparent}
      .pill{position:relative;overflow:hidden;height:44px;padding:0 14px;border-radius:22px;display:flex;align-items:center;font:inherit;font-size:14px;font-weight:600;color:var(--wv-text);background:rgba(var(--wv-neutral-rgb),.16);border:1px solid var(--wv-card-line);flex:none}
    `,
  ];

  private pending = new Map<string, { state: string; timer: number }>();
  private failed = new Map<string, number>();
  private format = new FormatCache();

  entities(): readonly string[] {
    return this.config.entities ?? [];
  }

  protected resetState(): void {
    super.resetState();
    for (const p of this.pending.values()) window.clearTimeout(p.timer);
    for (const timer of this.failed.values()) window.clearTimeout(timer);
    this.pending.clear();
    this.failed.clear();
  }

  private expectRow(id: string, state: string): void {
    window.clearTimeout(this.pending.get(id)?.timer);
    window.clearTimeout(this.failed.get(id));
    this.failed.delete(id);
    const timer = window.setTimeout(() => this.failRow(id), CONFIRM_MS);
    this.pending.set(id, { state, timer });
  }

  private failRow(id: string): void {
    const p = this.pending.get(id);
    if (!p) return;
    window.clearTimeout(p.timer);
    this.pending.delete(id);
    this.failed.set(
      id,
      window.setTimeout(() => {
        this.failed.delete(id);
        this.requestUpdate();
      }, FAILED_SHOWN_MS),
    );
    this.requestUpdate();
  }

  private get blinds(): boolean {
    return domainOf((this.config.entities ?? [])[0] ?? "") === "cover";
  }

  protected onPress(action: string): void {
    const hass = this.hass;
    if (!hass || this.disconnected) return;
    const members = groupMembers(hass, this.config.entities ?? []);
    if (action === "all-off") {
      const ids = members.filter((id) => (this.pending.get(id)?.state ?? hass.states[id].state) === "on");
      if (!ids.length) return;
      for (const id of ids) this.expectRow(id, "off");
      hass.callService(domainOf(ids[0]), "turn_off", {}, { entity_id: ids }).catch(() => ids.forEach((id) => this.failRow(id)));
      this.requestUpdate();
      return;
    }
    const split = action.indexOf(":");
    const id = action.slice(split + 1);
    const s = hass.states[id];
    if (!members.includes(id)) return;
    if (action.startsWith("more:") || this.blinds) {
      this.dispatchEvent(new CustomEvent("wallview-details", { bubbles: true, composed: true, cancelable: true, detail: { config: { type: "custom:wallview-tile", entity: id }, areaName: this.config.area } }));
      return;
    }
    if (s.state === "unavailable") return;
    const next = (this.pending.get(id)?.state ?? s.state) === "on" ? "off" : "on";
    this.expectRow(id, next);
    hass.callService(domainOf(id), next === "on" ? "turn_on" : "turn_off", {}, { entity_id: id }).catch(() => this.failRow(id));
    this.requestUpdate();
  }

  protected willUpdate(changed: PropertyValues): void {
    super.willUpdate(changed);
    const hass = this.hass;
    if (!hass) return;
    for (const [id, p] of this.pending) {
      if (hass.states[id]?.state === p.state) {
        window.clearTimeout(p.timer);
        this.pending.delete(id);
      }
    }
  }

  private line(hass: HomeAssistant, id: string, state: string): string {
    const lang = hass.locale?.language;
    if (this.failed.has(id)) return t(lang, "not_responding");
    const s = hass.states[id];
    if (state === "on" && typeof s.attributes.brightness === "number") return percent(hass, (s.attributes.brightness / 255) * 100);
    if (domainOf(id) === "cover" && typeof s.attributes.current_position === "number") return `${this.format.state(hass, id)} · ${percent(hass, s.attributes.current_position)}`;
    if (state !== s.state) return t(lang, state === "on" ? "on" : "off");
    return this.format.state(hass, id);
  }

  protected get unavailable(): boolean {
    return false;
  }

  render() {
    const hass = this.hass;
    if (!hass || !this.config) return nothing;
    const lang = hass.locale?.language;
    const ids = groupMembers(hass, this.config.entities ?? []);
    const on = ids.filter((id) => (this.pending.get(id)?.state ?? hass.states[id].state) === "on").length;
    const name = this.config.name ?? t(lang, (this.config.kind ?? (this.blinds ? "blinds" : "other_lights")) as StringKey);
    const subtitle = this.blinds ? (this.config.area ?? "") : [`${on} / ${ids.length} ${t(lang, "lights_on_short")}`, this.config.area].filter(Boolean).join(" · ");
    return html`<div class="wv-bg" style="position:absolute;inset:0"></div>
      ${this.bar(name, subtitle, !this.blinds && on ? html`<button class="pill" data-press="all-off">${t(lang, "turn_off")}</button>` : nothing)}
      <div class="list">
        ${ids.map((id) => {
          const s = hass.states[id];
          const state = this.pending.get(id)?.state ?? s.state;
          const lit = state === "on";
          const details = !this.blinds && hasDetails(s);
          const glyph = this.blinds ? "blinds" : isStrip(hass, id) ? "strip" : "bulb";
          return html`<div class="r${lit ? " on" : ""}${this.blinds && state !== "closed" ? " blue" : ""}${s.state === "unavailable" ? " unavailable" : ""}" data-press=${`row:${id}`}>
            <div class="ico">${icon(state === "unavailable" ? "offc" : glyph, 18)}</div>
            <div class="g"><div class="n">${entityName(hass, s, this.config.area)}</div><div class="s${this.pending.has(id) ? " pending" : ""}${this.failed.has(id) ? " warn" : ""}">${this.line(hass, id, state)}</div></div>
            ${details ? html`<div class="mz" data-press=${`more:${id}`}>${icon("more", 18)}</div>` : html`<div class="mz none"></div>`}
          </div>`;
        })}
      </div>`;
  }
}
