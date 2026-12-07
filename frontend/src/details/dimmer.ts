import { css, html, nothing, type PropertyValues } from "lit";
import type { HassEntity } from "../hass";
import { languageOf, t } from "../i18n";
import { entityName } from "../names";
import { icon } from "../icons";
import { fieldColour, hasWhiteMode, hueDistance, HUES, nearestField, PASTEL, read, showsWhite, supportsColour, UNCHANGED_MATCH, KEEP_MARK, VIVID, vivid, WHITE_EXACT } from "./colour";
import { CONFIRM_MS, ECHO_IGNORE_MS, SLOP, Throttle, WallViewDetail } from "./shared";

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

const contextOf = (result: unknown): string | undefined => (result as { context?: { id?: string } } | undefined)?.context?.id;

interface Call {
  ctx?: string;
  inFlight?: boolean;
}

interface Tap extends Call {
  field: number;
  saturation: number;
  before?: string;
  confirmed: boolean;
  ref?: HassEntity;
}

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
      .knob{position:absolute;left:94px;top:96px;width:32px;height:32px;border-radius:16px;background:#fff;will-change:transform;box-shadow:0 0 0 4px rgba(var(--wv-primary-rgb),.5)}
      .value{position:absolute;left:0;right:0;top:86px;height:52px;line-height:52px;text-align:center;font-size:44px;font-weight:600;letter-spacing:-1px;contain:layout paint}
      .value.word{font-size:28px;letter-spacing:0}
      .label{position:absolute;left:0;right:0;top:138px;text-align:center;font-size:13px;color:var(--wv-text-2)}
      .bulb{position:absolute;left:97px;top:56px;color:var(--wv-warm)}
      .off .bulb{color:var(--wv-text-2)}
      .presets{position:absolute;left:12px;right:12px;top:262px;height:44px;display:grid;grid-template-columns:repeat(3,1fr);gap:8px}
      .presets i,.sat i{width:12px;height:12px;border-radius:6px;flex:none}
      .presets.one{grid-template-columns:144px;justify-content:center}
      [hidden]{display:none!important}
      .cbtn{width:44px;height:44px;border-radius:22px;display:grid;place-items:center;flex:none;background:rgba(var(--wv-neutral-rgb),.12);border:1px solid var(--wv-card-line);margin-right:8px;padding:0;position:relative}
      .cbtn.on{border:1.5px solid var(--wv-primary);background:rgba(var(--wv-primary-rgb),.16)}
      .cbtn span{width:28px;height:28px;border-radius:50%;border:1px solid rgba(255,255,255,.25);background:conic-gradient(hsl(0 90% 58%),hsl(60 90% 55%),hsl(120 90% 50%),hsl(180 90% 50%),hsl(240 90% 62%),hsl(300 90% 60%),hsl(360 90% 58%))}
      .sw{position:absolute;left:12px;right:12px;top:60px;display:grid;grid-template-columns:repeat(4,1fr);grid-auto-rows:56px;gap:8px}
      .f{position:relative;border-radius:16px;border:1px solid rgba(255,255,255,.1);display:grid;place-items:center;background:hsl(var(--h) 90% var(--l))}
      .sw.pastel .f{background:hsl(var(--h) 70% 80%)}
      .f.on{outline:2px solid var(--wv-text);outline-offset:2px}
      .f b{width:24px;height:24px;border-radius:12px;background:rgba(var(--wv-surface-rgb),.55);color:#fff;display:grid;place-items:center;visibility:hidden}
      .f.on b{visibility:visible}
      .f.on.wait{outline-color:rgba(var(--wv-text-rgb),.6)}
      .f.on.wait b{color:rgba(255,255,255,.6);background:rgba(var(--wv-surface-rgb),.33)}
      .sat{position:absolute;left:12px;right:12px;top:256px;height:44px;display:grid;grid-template-columns:1fr 1fr;gap:8px}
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
  private view: "dimmer" | "colour" = "dimmer";
  private pastel = false;
  private tapped?: Tap;
  private colourThrottle = new Throttle();
  private whiteCall?: Call;
  private sent = 0;

  protected onPress(action: string): void {
    const s = this.stateObj;
    const hass = this.hass;
    if (action === "colour-back") {
      this.view = "dimmer";
      this.requestUpdate();
      return;
    }
    if (!s || !hass || this.disconnected || s.state === "unavailable") return;
    const id = s.entity_id;
    if (action === "power") {
      const next = this.shownOn(s.state) ? "off" : "on";
      this.power = next;
      this.expect.set("power", (h) => h.states[id]?.state === next);
      hass.callService("light", next === "on" ? "turn_on" : "turn_off", {}, { entity_id: id }).catch(() => this.expect.fail("power"));
      return;
    }
    if (action === "colour") {
      const r = read(s);
      this.pastel = r.showsColour && !vivid(r.saturation);
      this.view = "colour";
      this.requestUpdate();
      return;
    }
    if (action === "pastel" || action === "vivid") {
      this.pastel = action === "pastel";
      const field = read(s).showsColour ? this.markedField(s) : undefined;
      if (field !== undefined) this.tapField(s, field);
      this.requestUpdate();
      return;
    }
    if (action.startsWith("field:")) {
      this.tapField(s, Number(action.slice(6)));
      return;
    }
    if (action === "white") {
      this.tapWhite(s);
      return;
    }
    if (action.startsWith("kelvin:")) {
      const kelvin = Number(action.slice(7));
      this.kelvin = kelvin;
      this.whiteCommand(s, "kelvin", { color_temp_kelvin: kelvin }, (st) => read(st).on && read(st).mode === "color_temp" && nearKelvin(st.attributes.color_temp_kelvin, kelvin), (st) => nearKelvin(st.attributes.color_temp_kelvin, kelvin));
    }
  }

  private busy(): boolean {
    return this.expect.has("colour") || this.expect.has("kelvin") || this.expect.has("white") || !!this.tapped?.inFlight || !!this.whiteCall?.inFlight;
  }

  private whiteCommand(s: HassEntity, key: string, data: Record<string, unknown>, exactly: (st: HassEntity) => boolean, matches: (st: HassEntity) => boolean): void {
    const id = s.entity_id;
    const before = s.last_updated;
    const call: Call = {};
    const exact = exactly(s) && !this.busy();
    const unchanged = () => !!this.stateObj && this.stateObj.last_updated === before && exactly(this.stateObj);
    this.whiteCall = call;
    this.tapped = undefined;
    this.expect.drop("colour", "kelvin", "white");
    this.turningOn(s);
    if (!exact) this.expect.set(key, (h) => !!h.states[id] && ((!!call.ctx && h.states[id].context?.id === call.ctx) || (h.states[id].last_updated !== before && matches(h.states[id]))), CONFIRM_MS, unchanged);
    this.turnOn(data, call, () => this.expect.fail(key));
  }

  private turnOn(data: Record<string, unknown>, call: Call, failed: () => void): void {
    const seq = ++this.sent;
    call.inFlight = true;
    this.hass?.callService("light", "turn_on", data, { entity_id: this.config.entity }).then(
      (result) => {
        call.inFlight = false;
        if (seq !== this.sent) return;
        call.ctx = contextOf(result);
        this.requestUpdate();
      },
      () => {
        call.inFlight = false;
        failed();
      },
    );
  }

  private turningOn(s: HassEntity): void {
    if (s.state === "on") return;
    const id = s.entity_id;
    this.power = "on";
    this.expect.set("power", (h) => h.states[id]?.state === "on");
  }

  private tapField(s: HassEntity, field: number): void {
    const id = s.entity_id;
    const saturation = this.pastel ? PASTEL : VIVID;
    const previous = this.tapped;
    const kept = !!previous?.confirmed && previous.field === field && vivid(previous.saturation) === vivid(saturation) && !this.busy() && read(s).showsColour;
    const tap: Tap = { field, saturation, before: s.last_updated, confirmed: kept, ref: kept ? previous?.ref : undefined };
    this.tapped = tap;
    this.expect.drop("kelvin", "white");
    this.turningOn(s);
    if (!kept) this.expect.set("colour", (h) => this.colourConfirmed(h.states[id], tap), CONFIRM_MS, () => this.colourUnchanged(tap));
    this.colourThrottle.run(() => this.sendColour());
    this.requestUpdate();
  }

  private sendColour(): void {
    const tap = this.tapped;
    if (tap && this.inactive) {
      this.expect.drop("colour");
      return this.requestUpdate();
    }
    if (tap) this.turnOn({ hs_color: [HUES[tap.field][0], tap.saturation] }, tap, () => this.tapped === tap && this.expect.fail("colour"));
  }

  private colourConfirmed(s: HassEntity | undefined, tap: Tap): boolean {
    if (!s) return false;
    const r = read(s);
    const confirmed = (!!tap.ctx && s.context?.id === tap.ctx) || (s.last_updated !== tap.before && r.colourMode && nearestField(r.hue) === tap.field && vivid(r.saturation) === vivid(tap.saturation));
    if (confirmed) {
      tap.confirmed = true;
      tap.ref = s;
    }
    return confirmed;
  }

  private colourUnchanged(tap: Tap): boolean {
    const s = this.stateObj;
    if (!s || this.tapped !== tap) return false;
    const r = read(s);
    const unchanged = s.last_updated === tap.before && r.colourMode && hueDistance(r.hue, HUES[tap.field][0]) <= UNCHANGED_MATCH && vivid(r.saturation) === vivid(tap.saturation);
    if (unchanged) {
      tap.confirmed = true;
      tap.ref = s;
      tap.ctx = undefined;
      tap.inFlight = false;
    }
    return unchanged;
  }

  private keepsMark(s: HassEntity, tap: Tap): boolean {
    if (!tap.ref) return false;
    const r = read(s);
    const ref = read(tap.ref);
    return r.showsColour && hueDistance(r.hue, ref.hue) <= KEEP_MARK && vivid(r.saturation) === vivid(ref.saturation);
  }

  private tapWhite(s: HassEntity): void {
    const r = read(s);
    const data = hasWhiteMode(this.hass!, s) ? { white: true, ...(r.on ? {} : { brightness_pct: this.lastLevel || 50 }) } : { hs_color: [0, 0] };
    this.whiteCommand(s, "white", data, (st) => {
      const now = read(st);
      return now.on && (now.mode === "white" || (now.colourMode && now.saturation <= WHITE_EXACT));
    }, (st) => showsWhite(read(st)));
  }

  private markedField(s: HassEntity): number | undefined {
    const tap = this.tapped;
    if (tap && this.expect.has("colour")) return tap.field;
    const r = read(s);
    if (!r.on || r.effect) return undefined;
    if (tap?.confirmed && r.showsColour) return tap.field;
    return r.showsColour ? nearestField(r.hue) : undefined;
  }

  protected activeChanged(): void {
    if (!this.active && this.view !== "dimmer") {
      this.view = "dimmer";
      this.requestUpdate();
    }
  }

  private shownOn(state: string): boolean {
    return this.expect.has("power") ? this.power === "on" : state === "on";
  }

  protected flushPending(): void {
    this.throttle.settle();
    this.colourThrottle.settle();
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
    this.view = "dimmer";
    this.pastel = false;
    this.tapped = undefined;
    this.whiteCall = undefined;
    this.colourThrottle.cancel();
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
    const s = this.stateObj;
    const tap = this.tapped;
    if (s && tap?.confirmed && !this.expect.has("colour") && s !== tap.ref) {
      if ((tap.ctx && s.context?.id === tap.ctx) || (!tap.ctx && tap.inFlight)) tap.ref = s;
      else if (!this.keepsMark(s, tap)) this.tapped = undefined;
    }
    if (!this.drag && Date.now() >= this.ignoreUntil) this.level = this.currentLevel();
  }

  private pointerAngle(event: PointerEvent, rect: DOMRect): { angle: number; distance: number } {
    const scale = rect.width / 220;
    const dx = event.clientX - (rect.left + CENTER_X * scale);
    const dy = event.clientY - (rect.top + CENTER_Y * scale);
    return { angle: (Math.atan2(dy, dx) * 180) / Math.PI, distance: Math.hypot(dx, dy) / scale };
  }

  private down = (event: PointerEvent): void => {
    if (!event.isPrimary || this.inactive) return;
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
    if (this.inactive) {
      this.ignoreUntil = 0;
      return this.requestUpdate();
    }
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
    const text = this.level ? `${Math.round(this.level)}\u00a0%` : t(lang, this.levelUnknown ? "on" : "off");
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
    const cs = languageOf(lang) === "cs";
    const on = this.shownOn(s.state);
    const r = read(s);
    const modes = (s.attributes.supported_color_modes as string[] | undefined) ?? [];
    const colour = supportsColour(hass, s);
    const tempMode = r.on && r.mode === "color_temp" && !r.effect;
    const kelvin = typeof s.attributes.color_temp_kelvin === "number" ? s.attributes.color_temp_kelvin : undefined;
    const min = Number(s.attributes.min_color_temp_kelvin ?? 2000);
    const max = Number(s.attributes.max_color_temp_kelvin ?? 6500);
    const presets = modes.includes("color_temp")
      ? KELVIN_PRESETS.map(([key, k]) => [key, Math.max(min, Math.min(max, k))] as [string, number])
      : [];
    const colourPending = this.expect.has("colour") && !!this.tapped;
    const whitePending = this.expect.has("white") || this.expect.has("kelvin");
    const target = this.expect.has("kelvin") ? this.kelvin : tempMode && !colourPending ? kelvin : undefined;
    const closest = target === undefined ? undefined : presets.reduce<[string, number] | undefined>((best, p) => (!best || Math.abs(p[1] - target) < Math.abs(best[1] - target) ? p : best), undefined);
    const colors: Record<string, string> = { warm: "#FDBA74", neutral: "#FEF3C7", cool: "#DBEAFE" };
    const marked = this.markedField(s);
    const shownField = colourPending ? this.tapped!.field : !whitePending && r.showsColour ? marked : undefined;
    const shownPastel = colourPending ? this.tapped!.saturation === PASTEL : !vivid(r.saturation);
    const shown = shownField !== undefined ? fieldColour(shownField, shownPastel) : undefined;
    const [hue, lightness] = HUES[shownField ?? 10];
    const tint = shown ? `${hue}, ${shownPastel ? 70 : 90}%, ${shownPastel ? 80 : lightness}%` : undefined;
    const halo = tint ? `hsla(${tint}, ${on ? 0.22 : 0})` : `rgba(var(--wv-warm-rgb),${on ? 0.2 : 0})`;
    const haloEnd = tint ? `hsla(${tint}, 0)` : "rgba(var(--wv-warm-rgb),0)";
    const whiteOn = this.expect.has("white") || (showsWhite(r) && !this.tapped && !colourPending && !this.expect.has("kelvin"));
    const area = this.config.area ?? "";
    const subtitle = r.effect ? `${t(lang, "effect")}: ${r.effect}` : area;
    const power = html`<button class="power${on ? " on" : ""}${this.expect.has("power") ? " pending" : ""}" data-press="power" aria-label="power">${icon("power")}</button>`;
    const colourButton = colour ? html`<button class="cbtn${shown ? " on" : ""}${colourPending ? " pending" : ""}" data-press="colour" aria-label=${t(lang, "colour")}><span style=${shown ? `background:${shown}` : ""}></span></button>` : nothing;
    const pendingField = this.expect.has("colour");
    return html`<div class="wv-bg" style="position:absolute;inset:0"></div>
      ${this.view === "colour" ? this.bar(t(lang, "colour"), r.effect ? subtitle : [this.headerName(), area].filter(Boolean).join(" · "), power, "back", "colour-back") : this.header(html`${colourButton}${power}`, subtitle)}
      <div ?hidden=${this.view !== "dimmer"}>
        <div class="dial${on ? "" : " off"}" @pointerdown=${this.down} @pointermove=${this.move} @pointerup=${this.up} @pointercancel=${this.cancel}>
          <svg viewBox="0 0 220 216"><defs><radialGradient id="halo"><stop offset="0" style=${`stop-color:${halo}`}/><stop offset="1" style=${`stop-color:${haloEnd}`}/></radialGradient></defs><circle cx="110" cy="112" r="70" fill="url(#halo)"/><path d="M 44.9 177.1 A 92 92 0 1 1 175.1 177.1" fill="none" style="stroke:rgba(var(--wv-neutral-rgb),0.18)" stroke-width="20" stroke-linecap="round"/></svg>
          <svg viewBox="0 0 220 216"><defs><linearGradient id="grad" x1="0" y1="1" x2="1" y2="0"><stop offset="0" style="stop-color:var(--wv-primary-dark)"/><stop offset="0.5" style="stop-color:var(--wv-primary)"/><stop offset="1" style="stop-color:var(--wv-primary-light)"/></linearGradient></defs><path id="arc" d="M 44.9 177.1 A 92 92 0 1 1 175.1 177.1" fill="none" stroke="url(#grad)" stroke-width="20" stroke-linecap="round" pathLength="100" stroke-dasharray="100 100" stroke-dashoffset="100"/></svg>
          <div class="bulb" style=${shown && on ? `color:${shown}` : ""}>${icon("bulb", 26)}</div>
          <div class="value"></div>
          <div class="label">${t(lang, "brightness")}</div>
          <div class="knob"></div>
        </div>
        ${presets.length
          ? html`<div class="presets">${presets.map(([key, k]) => html`<div class="chip${closest?.[0] === key && on ? " on" : ""}${closest?.[0] === key && this.expect.has("kelvin") ? " pending" : ""}" data-press=${`kelvin:${k}`}><i style="background:${colors[key]}"></i><span>${t(lang, key as "warm")}</span></div>`)}</div>`
          : colour
            ? html`<div class="presets one"><div class="chip${whiteOn && on ? " on" : ""}${this.expect.has("white") ? " pending" : ""}" data-press="white"><i style="background:var(--wv-text)"></i><span>${t(lang, "white")}</span></div></div>`
            : nothing}
      </div>
      ${colour && this.view === "colour"
        ? html`<div>
            <div class="sw${this.pastel ? " pastel" : ""}">${HUES.map(([h, l, en, czech], i) => html`<div class="f${marked === i ? " on" : ""}${marked === i && pendingField ? " wait" : ""}" style="--h:${h};--l:${l}%" role="button" aria-label=${cs ? czech : en} data-press=${`field:${i}`}><b>${icon("check", 16)}</b></div>`)}</div>
            <div class="sat"><div class="chip${this.pastel ? " on" : ""}" data-press="pastel"><i style="background:${fieldColour(marked ?? 10, true)}"></i><span>${t(lang, "pastel")}</span></div><div class="chip${this.pastel ? "" : " on"}" data-press="vivid"><i style="background:${fieldColour(marked ?? 10, false)}"></i><span>${t(lang, "vivid")}</span></div></div>
          </div>`
        : nothing}`;
  }

  private headerName(): string {
    const s = this.stateObj;
    return this.config.name ?? (s && this.hass ? entityName(this.hass, s, this.config.area) : this.config.entity);
  }
}
