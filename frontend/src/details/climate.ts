import { css, html, nothing, type PropertyValues } from "lit";
import { degrees, numberFormat } from "../fmt";
import type { HassEntity, HomeAssistant } from "../hass";
import { t, type StringKey } from "../i18n";
import { icon, type IconName } from "../icons";
import { WallViewDetail } from "./shared";

const SEND_AFTER_MS = 800;
const MODE_ORDER = ["off", "heat", "cool", "heat_cool", "auto", "dry", "fan_only"];
const MODE_ICONS: Record<string, IconName> = { off: "power", heat: "flame", cool: "snow", heat_cool: "auto", auto: "auto", dry: "drop", fan_only: "fan" };

export const orderedModes = (modes: string[]): string[] => [...modes].sort((a, b) => (MODE_ORDER.indexOf(a) + 100) % 100 - (MODE_ORDER.indexOf(b) + 100) % 100);

const targetOf = (s: HassEntity): number | undefined => {
  const value = s.attributes.temperature;
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
};

const decimals = (step: number): number => (String(step).split(".")[1] ?? "").length;

export const stepTarget = (value: number, step: number, direction: 1 | -1, min: number, max: number): number =>
  Math.max(min, Math.min(max, Number((Math.round((value + direction * step) / step) * step).toFixed(decimals(step)))));

export const sameTarget = (reported: unknown, target: number, step: number): boolean => typeof reported === "number" && Math.abs(reported - target) < step / 2;

export class WallViewClimateDetail extends WallViewDetail {
  static styles = [
    ...WallViewDetail.styles,
    css`
      .round{position:absolute;top:96px;width:64px;height:64px;border-radius:32px;background:rgba(var(--wv-neutral-rgb),.16);border:1px solid var(--wv-card-line)}
      .minus{left:16px}
      .plus{right:16px}
      .target{position:absolute;left:80px;right:80px;top:60px;text-align:center}
      .target .label{font-size:14px;color:var(--wv-text-2)}
      .target .num{font-size:60px;font-weight:300;letter-spacing:-2px;line-height:72px}
      .target .action{display:flex;align-items:center;justify-content:center;gap:4px;font-size:14px;color:var(--wv-heat-pale)}
      .vals{position:absolute;left:16px;right:16px;top:190px;height:36px;display:flex;justify-content:center;align-items:center;gap:20px}
      .modes{position:absolute;left:12px;right:12px;top:244px;height:56px;display:grid;grid-template-columns:repeat(4,1fr);gap:8px}
      .mode{position:relative;overflow:hidden;border-radius:16px;background:var(--wv-card);border:1px solid var(--wv-card-line);display:flex;flex-direction:column;align-items:center;justify-content:center;gap:4px;font-size:13px;font-weight:500;color:var(--wv-text)}
      .mode span{max-width:66px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
      .mode svg{color:var(--wv-text-2)}
      .mode.on{border:1.5px solid var(--wv-heat);background:rgba(var(--wv-heat-rgb),.16)}
      .mode.on svg{color:var(--wv-heat-pale)}
      .list{position:absolute;left:0;right:0;top:56px;bottom:0;overflow-y:auto;overscroll-behavior:contain;scrollbar-width:none;touch-action:pan-y;will-change:transform;background:var(--wv-surface)}
      .row{position:relative;height:60px;display:flex;align-items:center;gap:12px;padding:0 16px;border-top:1px solid rgba(var(--wv-border-rgb),.6);font-size:16px;font-weight:500}
      .row.on{color:var(--wv-heat-pale)}
    `,
  ];

  protected failureInHeader = false;
  private target?: number;
  private unsent = false;
  private sendTimer = 0;
  private pendingMode?: string;
  private showModes = false;

  private limits(s: HassEntity): { step: number; min: number; max: number } {
    const step = Number(s.attributes.target_temp_step ?? 0) || (this.hass?.config?.unit_system?.temperature === "°F" ? 1 : 0.5);
    return { step, min: Number(s.attributes.min_temp ?? 7), max: Number(s.attributes.max_temp ?? 35) };
  }

  protected onPress(action: string): void {
    const s = this.stateObj;
    const hass = this.hass;
    if (action === "modes-back") {
      this.showModes = false;
      this.requestUpdate();
      return;
    }
    if (!s || !hass || this.disconnected) return;
    if (action === "minus" || action === "plus") {
      const live = targetOf(s);
      if (live === undefined) return;
      const current = this.target ?? live;
      const { step, min, max } = this.limits(s);
      this.target = stepTarget(current, step, action === "plus" ? 1 : -1, min, max);
      this.unsent = true;
      window.clearTimeout(this.sendTimer);
      this.sendTimer = window.setTimeout(() => this.sendTarget(), SEND_AFTER_MS);
      this.requestUpdate();
      return;
    }
    if (action === "more") {
      this.showModes = true;
      this.requestUpdate();
      return;
    }
    if (action.startsWith("mode:")) {
      const mode = action.slice(5);
      const id = s.entity_id;
      this.pendingMode = mode;
      this.showModes = false;
      this.expect.set("mode", (h) => h.states[id]?.state === mode);
      hass.callService("climate", "set_hvac_mode", { hvac_mode: mode }, { entity_id: id }).catch(this.expect.catcher("mode"));
    }
  }

  private sendTarget(): void {
    window.clearTimeout(this.sendTimer);
    const s = this.stateObj;
    const target = this.target;
    this.unsent = false;
    if (this.dropIfInactive("target")) {
      this.target = undefined;
      return;
    }
    if (!s || !this.hass || target === undefined) return;
    if (targetOf(s) === undefined) {
      this.target = undefined;
      return;
    }
    const id = s.entity_id;
    const { step } = this.limits(s);
    this.expect.set("target", (h) => sameTarget(h.states[id]?.attributes.temperature, target, step));
    this.hass.callService("climate", "set_temperature", { temperature: target }, { entity_id: id }).catch(this.expect.catcher("target"));
  }

  protected flushPending(): void {
    if (this.unsent) this.sendTarget();
  }

  protected resetState(): void {
    super.resetState();
    window.clearTimeout(this.sendTimer);
    this.target = undefined;
    this.unsent = false;
    this.pendingMode = undefined;
    this.showModes = false;
  }

  protected willUpdate(changed: PropertyValues): void {
    super.willUpdate(changed);
    const s = this.stateObj;
    if (!s || targetOf(s) === undefined) {
      window.clearTimeout(this.sendTimer);
      this.unsent = false;
      this.expect.drop("target");
    }
    if (!this.unsent && !this.expect.has("target")) this.target = undefined;
    if (!this.expect.has("mode")) this.pendingMode = undefined;
  }

  private modeLabel(hass: HomeAssistant, s: HassEntity, mode: string, short = false): string {
    if (short && MODE_ORDER.includes(mode)) return t(hass.locale?.language, `mode_${mode}` as StringKey);
    return hass.formatEntityState ? hass.formatEntityState(s, mode) : mode;
  }

  render() {
    const s = this.stateObj;
    const hass = this.hass;
    if (!s || !hass) return nothing;
    const lang = hass.locale?.language;
    const modes = orderedModes((s.attributes.hvac_modes as string[] | undefined) ?? []);
    const current = this.pendingMode ?? s.state;
    if (this.showModes) {
      return html`<div class="wv-bg" style="position:absolute;inset:0"></div>
        <div class="bar"><button class="back" data-press="modes-back" data-nav aria-label="back">${icon("back")}</button><div class="t2"><span class="title">${t(lang, "modes")}</span></div></div>
        <div class="list">${modes.map((m) => html`<div class="row${m === current ? " on" : ""}" data-press=${`mode:${m}`}>${icon(MODE_ICONS[m] ?? "auto", 20)}<span>${this.modeLabel(hass, s, m)}</span></div>`)}</div>`;
    }
    const live = targetOf(s);
    const shown = live === undefined ? undefined : (this.target ?? live);
    const hasTarget = shown !== undefined;
    const action = s.attributes.hvac_action;
    const actionText = action !== undefined && hass.formatEntityAttributeValue ? hass.formatEntityAttributeValue(s, "hvac_action") : "";
    const visible = modes.length > 4 ? [...modes.slice(0, 3)] : modes;
    if (modes.length > 4 && !visible.includes(current) && modes.includes(current)) visible[2] = current;
    const unavailable = s.state === "unavailable" || this.showsOffline;
    return html`<div class="wv-bg" style="position:absolute;inset:0"></div>
      ${this.header()}
      ${hasTarget
        ? html`<button class="round minus" data-press="minus" ?disabled=${unavailable} aria-label="−">${icon("minus", 26)}</button>
            <button class="round plus" data-press="plus" ?disabled=${unavailable} aria-label="+">${icon("plus", 26)}</button>
            <div class="target"><div class="label">${t(lang, "target")}</div><div class="num${this.target !== undefined ? " pending" : ""}">${degrees(hass, shown, 1)}</div><div class="action${this.expect.failed ? " warn" : ""}">${this.expect.failed ? html`${icon("alert", 14)}${t(lang, "not_responding")}` : action === "heating" ? html`${icon("flame", 14)}${actionText}` : html`<span style="color:var(--wv-text-2)">${actionText}</span>`}</div></div>`
        : html`<div class="target"><div class="label">${t(lang, "now")}</div><div class="num">${typeof s.attributes.current_temperature === "number" ? degrees(hass, s.attributes.current_temperature, 1) : "—"}</div></div>`}
      <div class="vals">
        ${typeof s.attributes.current_temperature === "number" && hasTarget ? html`<div class="v">${icon("thermo", 18)}<span>${t(lang, "now")} ${degrees(hass, s.attributes.current_temperature, 1)}</span></div>` : nothing}
        ${typeof s.attributes.current_humidity === "number" ? html`<div class="v">${icon("drop", 18)}<span>${numberFormat(lang, { maximumFractionDigits: 0 }).format(s.attributes.current_humidity)}\u00a0%</span></div>` : nothing}
      </div>
      ${modes.length
        ? html`<div class="modes">${visible.map((m) => html`<div class="mode${m === current ? " on" : ""}${m === this.pendingMode ? " pending" : ""}" data-press=${`mode:${m}`}>${icon(MODE_ICONS[m] ?? "auto", 18)}<span>${this.modeLabel(hass, s, m, true)}</span></div>`)}${modes.length > 4 ? html`<div class="mode" data-press="more">${icon("more", 18)}<span>${t(lang, "more")}</span></div>` : nothing}</div>`
        : nothing}`;
  }
}
