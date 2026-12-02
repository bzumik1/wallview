import { css, html, nothing } from "lit";
import { percent } from "../fmt";
import { domainOf, type HomeAssistant } from "../hass";
import { t, type StringKey } from "../i18n";
import { icon } from "../icons";
import { entityName, isStrip } from "../names";
import { hasDetails } from "../cards/tile";
import { WallViewDetail, type DetailConfig } from "./shared";

export interface ListConfig extends DetailConfig {
  kind?: string;
}

const CONFIRM_MS = 5000;

export class WallViewListDetail extends WallViewDetail<ListConfig> {
  static styles = [
    ...WallViewDetail.styles,
    css`
      .list{position:absolute;left:0;right:0;top:52px;bottom:0;overflow-y:auto;overscroll-behavior:contain;scrollbar-width:none;touch-action:pan-y;will-change:transform}
      .list::-webkit-scrollbar{display:none}
      .r{position:relative;height:60px;display:flex;align-items:center;gap:12px;padding:0 0 0 14px;border-top:1px solid rgba(46,58,77,.6)}
      .r:first-child{border-top:none}
      .ico{width:36px;height:36px;border-radius:18px;display:grid;place-items:center;background:rgba(148,163,184,.14);color:var(--wv-text-2);flex:none}
      .r.on .ico{background:rgba(251,191,36,.24);color:var(--wv-warm)}
      .r.blue .ico{background:rgba(10,132,255,.24);color:var(--wv-primary-light)}
      .g{flex:1;min-width:0}
      .n{font-size:16px;font-weight:500;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
      .s{font-size:13px;color:var(--wv-text-2)}
      .r.on .s{color:#fde68a}
      .mz{width:48px;height:60px;display:grid;place-items:center;color:var(--wv-text-2);flex:none;border-left:1px solid rgba(46,58,77,.6);position:relative}
      .mz.none{border-left-color:transparent}
      .pill{position:relative;overflow:hidden;height:44px;padding:0 14px;border-radius:22px;display:flex;align-items:center;font:inherit;font-size:14px;font-weight:600;color:var(--wv-text);background:rgba(148,163,184,.16);border:1px solid var(--wv-card-line);flex:none}
    `,
  ];

  private pending = new Map<string, { state: string; timer: number }>();
  private failed = new Set<string>();

  entities(): readonly string[] {
    return this.config.entities ?? [];
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    for (const p of this.pending.values()) window.clearTimeout(p.timer);
    this.pending.clear();
  }

  private get blinds(): boolean {
    return domainOf((this.config.entities ?? [])[0] ?? "") === "cover";
  }

  protected onPress(action: string): void {
    const hass = this.hass;
    if (!hass || this.disconnected) return;
    if (action === "all-off") {
      const ids = (this.config.entities ?? []).filter((id) => hass.states[id]?.state === "on");
      if (ids.length) hass.callService("light", "turn_off", {}, { entity_id: ids });
      return;
    }
    if (action.startsWith("more:") || (this.blinds && action.startsWith("row:"))) {
      this.dispatchEvent(new CustomEvent("wallview-details", { bubbles: true, composed: true, cancelable: true, detail: { config: { type: "custom:wallview-tile", entity: action.slice(5) }, areaName: this.config.area } }));
      return;
    }
    if (action.startsWith("row:")) {
      const id = action.slice(4);
      const s = hass.states[id];
      if (!s || s.state === "unavailable") return;
      const next = s.state === "on" ? "off" : "on";
      window.clearTimeout(this.pending.get(id)?.timer);
      this.failed.delete(id);
      const timer = window.setTimeout(() => {
        this.pending.delete(id);
        this.failed.add(id);
        window.setTimeout(() => (this.failed.delete(id), this.requestUpdate()), 4000);
        this.requestUpdate();
      }, CONFIRM_MS);
      this.pending.set(id, { state: next, timer });
      hass.callService(domainOf(id), next === "on" ? "turn_on" : "turn_off", {}, { entity_id: id }).catch(() => undefined);
      this.requestUpdate();
    }
  }

  willUpdate(): void {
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
    if (domainOf(id) === "cover" && typeof s.attributes.current_position === "number") return `${hass.formatEntityState ? hass.formatEntityState(s) : s.state} · ${percent(hass, s.attributes.current_position)}`;
    if (state !== s.state) return t(lang, state === "on" ? "on" : "off");
    return hass.formatEntityState ? hass.formatEntityState(s) : state;
  }

  render() {
    const hass = this.hass;
    if (!hass || !this.config) return nothing;
    const lang = hass.locale?.language;
    const ids = (this.config.entities ?? []).filter((id) => hass.states[id]);
    const on = ids.filter((id) => (this.pending.get(id)?.state ?? hass.states[id].state) === "on").length;
    const name = this.config.name ?? t(lang, (this.config.kind ?? (this.blinds ? "blinds" : "other_lights")) as StringKey);
    const subtitle = this.blinds ? (this.config.area ?? "") : [`${on} / ${ids.length} ${t(lang, "lights_on_short")}`, this.config.area].filter(Boolean).join(" · ");
    return html`<div class="wv-bg" style="position:absolute;inset:0"></div>
      <div class="bar"><button class="back" data-press="back" aria-label="back">${icon("back")}</button><div class="t2"><span class="title">${name}</span><div class="st">${subtitle}</div></div>${!this.blinds && on ? html`<button class="pill" data-press="all-off">${t(lang, "turn_off")}</button>` : nothing}</div>
      <div class="list">
        ${ids.map((id) => {
          const s = hass.states[id];
          const state = this.pending.get(id)?.state ?? s.state;
          const lit = state === "on";
          const details = !this.blinds && hasDetails(s);
          const glyph = this.blinds ? "blinds" : isStrip(hass, id) ? "strip" : "bulb";
          return html`<div class="r${lit ? " on" : ""}${this.blinds && state !== "closed" ? " blue" : ""}" data-press=${`row:${id}`}>
            <div class="ico">${icon(state === "unavailable" ? "offc" : glyph, 18)}</div>
            <div class="g"><div class="n">${entityName(hass, s, this.config.area)}</div><div class="s${this.pending.has(id) ? " pending" : ""}${this.failed.has(id) ? " warn" : ""}">${this.line(hass, id, state)}</div></div>
            ${details ? html`<div class="mz" data-press=${`more:${id}`}>${icon("more", 18)}</div>` : html`<div class="mz none"></div>`}
          </div>`;
        })}
      </div>`;
  }
}
