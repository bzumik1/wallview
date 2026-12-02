import { css, html, nothing, type PropertyValues } from "lit";
import { t } from "../i18n";
import { icon } from "../icons";
import { ECHO_IGNORE_MS, SLOP, Throttle, WallViewDetail } from "./shared";

const START = 135;
const SWEEP = 270;
const CENTER_X = 110;
const CENTER_Y = 112;
const BAND_IN = 70;
const BAND_OUT = 114;
const STEP = 10;
const KNOB_LEVELS = 4;

export const levelToAngle = (level: number): number => START + ((level - 1) / 99) * SWEEP;

export const angleToLevel = (angle: number): number => {
  const relative = (((angle - START) % 360) + 360) % 360;
  if (relative > SWEEP) return relative - SWEEP < (360 - SWEEP) / 2 ? 100 : 1;
  return 1 + (relative / SWEEP) * 99;
};

export const tapStep = (level: number, touchLevel: number): number | undefined =>
  Math.abs(touchLevel - level) <= KNOB_LEVELS ? undefined : Math.max(1, Math.min(100, level + (touchLevel > level ? STEP : -STEP)));

const nearKelvin = (actual: unknown, wanted: number): boolean => typeof actual === "number" && Math.abs(actual - wanted) <= wanted * 0.03;

const KELVIN_PRESETS: [string, number][] = [
  ["warm", 2700],
  ["neutral", 4000],
  ["cool", 6500],
];

export class WallViewDimmerDetail extends WallViewDetail {
  static styles = [
    ...WallViewDetail.styles,
    css`
      .dial{position:absolute;left:50px;top:48px;width:220px;height:216px;contain:strict;touch-action:none}
      .dial svg{position:absolute;inset:0}
      .knob{position:absolute;left:94px;top:96px;width:32px;height:32px;border-radius:16px;background:#fff;will-change:transform;box-shadow:0 0 0 4px rgba(10,132,255,.5)}
      .value{position:absolute;left:0;right:0;top:86px;height:52px;line-height:52px;text-align:center;font-size:44px;font-weight:600;letter-spacing:-1px;contain:layout paint}
      .value.word{font-size:28px;letter-spacing:0}
      .label{position:absolute;left:0;right:0;top:138px;text-align:center;font-size:13px;color:var(--wv-text-2)}
      .bulb{position:absolute;left:97px;top:56px;color:var(--wv-warm)}
      .off .bulb{color:var(--wv-text-2)}
      .presets{position:absolute;left:12px;right:12px;top:262px;height:44px;display:grid;grid-template-columns:repeat(3,1fr);gap:8px}
      .presets i{width:12px;height:12px;border-radius:6px;flex:none}
    `,
  ];

  private level = 0;
  private drag?: { pointer: number; startAngle: number; startLevel: number; x: number; y: number; moved: boolean; rect: DOMRect };
  private frame = 0;
  private ignoreUntil = 0;
  private throttle = new Throttle();
  private power?: "on" | "off";
  private kelvin?: number;
  private lastLevel = 0;
  private levelUnknown = false;

  protected onPress(action: string): void {
    const s = this.stateObj;
    const hass = this.hass;
    if (!s || !hass || this.disconnected || s.state === "unavailable") return;
    const id = s.entity_id;
    if (action === "power") {
      const next = this.shownOn(s.state) ? "off" : "on";
      this.power = next;
      this.expect.set("power", (h) => h.states[id]?.state === next);
      hass.callService("light", next === "on" ? "turn_on" : "turn_off", {}, { entity_id: id }).catch(() => this.expect.fail("power"));
      return;
    }
    if (action.startsWith("kelvin:")) {
      const kelvin = Number(action.slice(7));
      this.kelvin = kelvin;
      this.expect.set("kelvin", (h) => nearKelvin(h.states[id]?.attributes.color_temp_kelvin, kelvin));
      hass.callService("light", "turn_on", { color_temp_kelvin: kelvin }, { entity_id: id }).catch(() => this.expect.fail("kelvin"));
    }
  }

  private shownOn(state: string): boolean {
    return this.expect.has("power") ? this.power === "on" : state === "on";
  }

  protected flushPending(): void {
    this.throttle.settle();
  }

  protected resetState(): void {
    super.resetState();
    this.throttle.cancel();
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    this.drag = undefined;
    this.ignoreUntil = 0;
    this.power = undefined;
    this.kelvin = undefined;
    this.lastLevel = 0;
  }

  private currentLevel(): number {
    const s = this.stateObj;
    this.levelUnknown = false;
    if (!s || !this.shownOn(s.state)) return 0;
    const b = s.attributes.brightness;
    if (s.state === "on") this.lastLevel = typeof b === "number" ? Math.max(1, Math.round((b / 255) * 100)) : 100;
    if (this.lastLevel) return this.lastLevel;
    this.levelUnknown = true;
    return 0;
  }

  protected willUpdate(changed: PropertyValues): void {
    super.willUpdate(changed);
    if (!this.drag && Date.now() >= this.ignoreUntil) this.level = this.currentLevel();
  }

  private pointerAngle(event: PointerEvent, rect: DOMRect): { angle: number; distance: number } {
    const scale = rect.width / 220;
    const dx = event.clientX - (rect.left + CENTER_X * scale);
    const dy = event.clientY - (rect.top + CENTER_Y * scale);
    return { angle: (Math.atan2(dy, dx) * 180) / Math.PI, distance: Math.hypot(dx, dy) / scale };
  }

  private down = (event: PointerEvent): void => {
    if (!event.isPrimary || this.disconnected) return;
    const dial = event.currentTarget as HTMLElement;
    const rect = dial.getBoundingClientRect();
    const { angle, distance } = this.pointerAngle(event, rect);
    if (distance < BAND_IN || distance > BAND_OUT) return;
    dial.setPointerCapture(event.pointerId);
    this.drag = { pointer: event.pointerId, startAngle: angle, startLevel: Math.max(1, this.level), x: event.clientX, y: event.clientY, moved: false, rect };
  };

  private move = (event: PointerEvent): void => {
    const d = this.drag;
    if (!d || event.pointerId !== d.pointer) return;
    if (!d.moved && Math.hypot(event.clientX - d.x, event.clientY - d.y) <= SLOP) return;
    d.moved = true;
    let delta = this.pointerAngle(event, d.rect).angle - d.startAngle;
    if (delta > 180) delta -= 360;
    if (delta < -180) delta += 360;
    this.level = Math.max(1, Math.min(100, d.startLevel + (delta / SWEEP) * 99));
    if (!this.frame) this.frame = requestAnimationFrame(() => ((this.frame = 0), this.paint()));
    if (this.stateObj?.state === "on") this.throttle.run(() => this.send(false));
  };

  private up = (event: PointerEvent): void => {
    const d = this.drag;
    if (!d || event.pointerId !== d.pointer) return;
    this.drag = undefined;
    if (!d.moved) {
      const level = tapStep(Math.max(1, this.level), angleToLevel(this.pointerAngle(event, d.rect).angle));
      if (level === undefined) return;
      this.level = level;
      this.paint();
    }
    this.throttle.flush(() => this.send(true));
  };

  private cancel = (): void => {
    this.drag = undefined;
    this.requestUpdate();
  };

  private send(final: boolean): void {
    const s = this.stateObj;
    if (!s || !this.hass) return;
    this.ignoreUntil = Date.now() + ECHO_IGNORE_MS;
    this.hass.callService("light", "turn_on", { brightness_pct: Math.round(this.level) }, { entity_id: s.entity_id });
    if (final) window.setTimeout(() => this.requestUpdate(), ECHO_IGNORE_MS + 50);
  }

  private paint(): void {
    const root = this.renderRoot;
    const arc = root.querySelector<SVGPathElement>("#arc");
    const knob = root.querySelector<HTMLElement>(".knob");
    const value = root.querySelector<HTMLElement>(".value");
    if (arc) {
      arc.style.strokeDashoffset = String(100 - this.level);
      arc.style.visibility = this.level ? "" : "hidden";
    }
    if (knob) knob.style.transform = `rotate(${levelToAngle(Math.max(1, this.level))}deg) translateX(92px)`;
    const lang = this.hass?.locale?.language;
    const text = this.level ? `${Math.round(this.level)} %` : t(lang, this.levelUnknown ? "on" : "off");
    if (value && value.textContent !== text) value.textContent = text;
    value?.classList.toggle("pending", this.expect.has("power"));
    value?.classList.toggle("word", !this.level);
  }

  updated(): void {
    this.paint();
  }

  render() {
    const s = this.stateObj;
    const hass = this.hass;
    if (!s || !hass) return nothing;
    const lang = hass.locale?.language;
    const on = this.shownOn(s.state);
    const modes = (s.attributes.supported_color_modes as string[] | undefined) ?? [];
    const kelvin = typeof s.attributes.color_temp_kelvin === "number" ? s.attributes.color_temp_kelvin : undefined;
    const min = Number(s.attributes.min_color_temp_kelvin ?? 2000);
    const max = Number(s.attributes.max_color_temp_kelvin ?? 6500);
    const presets = modes.includes("color_temp")
      ? KELVIN_PRESETS.map(([key, k]) => [key, Math.max(min, Math.min(max, k))] as [string, number])
      : [];
    const target = this.expect.has("kelvin") ? this.kelvin : kelvin;
    const closest = target === undefined ? undefined : presets.reduce<[string, number] | undefined>((best, p) => (!best || Math.abs(p[1] - target) < Math.abs(best[1] - target) ? p : best), undefined);
    const colors: Record<string, string> = { warm: "#FDBA74", neutral: "#FEF3C7", cool: "#DBEAFE" };
    return html`<div class="wv-bg" style="position:absolute;inset:0"></div>
      ${this.header(html`<button class="power${on ? " on" : ""}${this.expect.has("power") ? " pending" : ""}" data-press="power" aria-label="power">${icon("power")}</button>`)}
      <div class="dial${on ? "" : " off"}" @pointerdown=${this.down} @pointermove=${this.move} @pointerup=${this.up} @pointercancel=${this.cancel}>
        <svg viewBox="0 0 220 216"><defs><radialGradient id="halo"><stop offset="0" stop-color="rgba(251,191,36,${on ? 0.2 : 0})"/><stop offset="1" stop-color="rgba(251,191,36,0)"/></radialGradient></defs><circle cx="110" cy="112" r="70" fill="url(#halo)"/><path d="M 44.9 177.1 A 92 92 0 1 1 175.1 177.1" fill="none" stroke="rgba(148,163,184,0.18)" stroke-width="20" stroke-linecap="round"/></svg>
        <svg viewBox="0 0 220 216"><defs><linearGradient id="grad" x1="0" y1="1" x2="1" y2="0"><stop offset="0" stop-color="#003DFF"/><stop offset="0.5" stop-color="#0A84FF"/><stop offset="1" stop-color="#5AC8FF"/></linearGradient></defs><path id="arc" d="M 44.9 177.1 A 92 92 0 1 1 175.1 177.1" fill="none" stroke="url(#grad)" stroke-width="20" stroke-linecap="round" pathLength="100" stroke-dasharray="100 100" stroke-dashoffset="100"/></svg>
        <div class="bulb">${icon("bulb", 26)}</div>
        <div class="value"></div>
        <div class="label">${t(lang, "brightness")}</div>
        <div class="knob"></div>
      </div>
      ${presets.length
        ? html`<div class="presets">${presets.map(([key, k]) => html`<div class="chip${closest?.[0] === key && on ? " on" : ""}${closest?.[0] === key && this.expect.has("kelvin") ? " pending" : ""}" data-press=${`kelvin:${k}`}><i style="background:${colors[key]}"></i><span>${t(lang, key as "warm")}</span></div>`)}</div>`
        : nothing}`;
  }
}
