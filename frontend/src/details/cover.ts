import { css, html, nothing, type PropertyValues } from "lit";
import { percent as formatPercent } from "../fmt";
import type { HassEntity, HomeAssistant } from "../hass";
import { t } from "../i18n";
import { icon } from "../icons";
import { HOLD_MS, SLOP, WallViewDetail } from "./shared";

const OPEN = 1;
const CLOSE = 2;
const SET_POSITION = 4;
const STOP = 8;
const OPEN_TILT = 16;
const CLOSE_TILT = 32;
const DOOR_CLASSES = new Set(["garage", "gate", "door"]);
const WINDOW_HEIGHT = 240;
const TILT_WINDOW_HEIGHT = 188;
const POSITION_TOLERANCE = 2;
const MOVING = new Set(["opening", "closing"]);

type Direction = "opening" | "closing";

const reached = (direction: Direction, state: string | undefined): boolean =>
  direction === "opening" ? state === "opening" || state === "open" : state === "closing" || state === "closed";

export class WallViewCoverDetail extends WallViewDetail {
  static styles = [
    ...WallViewDetail.styles,
    css`
      .win{position:absolute;left:16px;top:60px;width:128px;border-radius:16px;border:1px solid var(--wv-card-line);background:var(--outside,linear-gradient(180deg,#1e3a5f,#2563eb 140%));overflow:hidden;touch-action:none}
      .slats{position:absolute;left:0;right:0;top:-240px;height:240px;background:repeating-linear-gradient(180deg,#cbd5e1 0 7px,var(--wv-neutral) 7px 9px);will-change:transform}
      .grip{position:absolute;left:44px;width:40px;height:6px;border-radius:3px;background:var(--wv-text);top:-3px;box-shadow:0 0 0 4px rgba(var(--wv-surface-rgb),.35);will-change:transform}
      .door{position:absolute;left:16px;top:60px;width:128px;height:240px;border-radius:16px;border:1px solid var(--wv-card-line);display:grid;place-items:center;color:var(--wv-text-2);background:var(--wv-card)}
      .val{position:absolute;left:160px;top:50px}
      .big{font-size:44px;font-weight:600;letter-spacing:-1px;line-height:48px;white-space:nowrap}
      .big.pending{font-size:32px}
      .word{font-size:16px;color:var(--wv-text-2)}
      .col{position:absolute;left:160px;right:16px;display:flex;flex-direction:column;gap:6px}
      .col .btn{height:56px}
      .col.short .btn{height:54px}
      .tilt{position:absolute;left:16px;width:128px;top:256px;height:44px;display:grid;grid-template-columns:1fr 1fr;gap:8px}
      .tilt .btn{height:44px;border-radius:14px}
      .tcap{position:absolute;left:16px;width:128px;top:302px;text-align:center;font-size:13px;line-height:16px;color:var(--wv-text-2)}
    `,
  ];

  #preview?: number;
  #target?: number;
  #moving?: Direction;
  #held?: string;
  #sawMoving = false;
  #lastPosition?: number;
  #drag?: { pointer: number; x: number; y: number; start: number; height: number };

  get #isDoor(): boolean {
    return DOOR_CLASSES.has(String(this.stateObj?.attributes.device_class ?? ""));
  }

  get #features(): number {
    return Number(this.stateObj?.attributes.supported_features ?? 0);
  }

  #call(service: string, data: Record<string, unknown> = {}, key?: string): void {
    const s = this.stateObj;
    if (!s || !this.hass || this.disconnected) return;
    this.hass.callService("cover", service, data, { entity_id: s.entity_id }).catch(key ? this.expect.catcher(key) : () => undefined);
  }

  #move(direction: Direction, key: string): void {
    const id = this.config.entity;
    this.#moving = direction;
    this.expect.set(key, (h) => reached(direction, h.states[id]?.state));
    this.#call(direction === "opening" ? "open_cover" : "close_cover", {}, key);
  }

  protected onPress(action: string): void {
    const s = this.stateObj;
    if (!s || s.state === "unavailable") return;
    const id = s.entity_id;
    if (action === "stop") {
      this.expect.clear();
      this.#moving = undefined;
      this.#held = undefined;
      this.expect.set("stop", (h) => !MOVING.has(h.states[id]?.state ?? ""));
      this.#call("stop_cover", {}, "stop");
      return;
    }
    if (this.#isDoor) return;
    if (action === "open") this.#move("opening", "move");
    if (action === "close") this.#move("closing", "move");
    if (action === "tilt-open" || action === "tilt-close") {
      const end = action === "tilt-open" ? 100 : 0;
      const start = s.attributes.current_tilt_position;
      this.expect.set("tilt", (h) => {
        const tilt = h.states[id]?.attributes.current_tilt_position;
        return tilt !== start || tilt === end || typeof tilt !== "number";
      });
      this.#call(action === "tilt-open" ? "open_cover_tilt" : "close_cover_tilt", {}, "tilt");
    }
  }

  protected onHold(action: string): void {
    if (!this.#isDoor || this.expect.has("hold") || (action !== "open" && action !== "close")) return;
    this.#held = action;
    this.#move(action === "open" ? "opening" : "closing", "hold");
  }

  protected resetState(): void {
    super.resetState();
    this.#preview = undefined;
    this.#target = undefined;
    this.#moving = undefined;
    this.#held = undefined;
    this.#sawMoving = false;
    this.#lastPosition = undefined;
    this.#drag = undefined;
  }

  #windowHeight(): number {
    return this.#features & (OPEN_TILT | CLOSE_TILT) ? TILT_WINDOW_HEIGHT : WINDOW_HEIGHT;
  }

  get #canDrag(): boolean {
    return this.isConnected && !this.inactive && !this.showsOffline && !this.#isDoor && !!(this.#features & SET_POSITION);
  }

  #endDrag(): void {
    this.ownerDocument.removeEventListener("pointerdown", this.flushPending, true);
    this.#drag = undefined;
    this.#preview = undefined;
  }

  protected flushPending = (): void => {
    if (!this.#drag) return;
    this.#endDrag();
    this.#paint();
  };

  #down = (event: PointerEvent): void => {
    this.flushPending();
    if (!event.isPrimary || !this.#canDrag) return;
    const element = event.currentTarget as HTMLElement;
    element.setPointerCapture(event.pointerId);
    this.ownerDocument.addEventListener("pointerdown", this.flushPending, true);
    this.#drag = { pointer: event.pointerId, x: event.clientX, y: event.clientY, start: this.#shownPosition(), height: element.getBoundingClientRect().height || this.#windowHeight() };
  };

  #dragMove = (event: PointerEvent): void => {
    const d = this.#drag;
    if (!d || event.pointerId !== d.pointer) return;
    if (!this.#canDrag) return this.flushPending();
    const dy = event.clientY - d.y;
    if (this.#preview === undefined) {
      const dx = Math.abs(event.clientX - d.x);
      if (Math.max(dx, Math.abs(dy)) <= SLOP) return;
      if (Math.abs(dy) < 1.5 * dx) return this.flushPending();
    }
    this.#preview = Math.max(0, Math.min(100, Math.round(d.start - (dy / d.height) * 100)));
    this.#paint();
  };

  #up = (event: PointerEvent): void => {
    const d = this.#drag;
    if (!d || event.pointerId !== d.pointer) return;
    const target = this.#preview;
    if (event.type !== "pointerup" || target === undefined || !this.#canDrag) return this.flushPending();
    this.#endDrag();
    const id = this.config.entity;
    this.#target = target;
    this.#sawMoving = false;
    this.#lastPosition = this.#position();
    this.expect.set("position", (h) => {
      const s = h.states[id];
      const position = s?.attributes.current_position;
      if (typeof position === "number" && Math.abs(position - target) <= POSITION_TOLERANCE) return true;
      return this.#sawMoving && !MOVING.has(s?.state ?? "");
    });
    this.#call("set_cover_position", { position: target }, "position");
  };

  #position(s: HassEntity | undefined = this.stateObj): number {
    const p = s?.attributes.current_position;
    if (typeof p === "number") return p;
    return s?.state === "open" ? 100 : 0;
  }

  #shownPosition(): number {
    return this.#preview ?? (this.expect.has("position") && this.#target !== undefined ? this.#target : this.#position());
  }

  protected willUpdate(changed: PropertyValues): void {
    const s = this.stateObj;
    if (this.#drag && !this.#canDrag) this.flushPending();
    if (s && this.expect.has("position")) {
      if (MOVING.has(s.state)) this.#sawMoving = true;
      const position = this.#position(s);
      if (position !== this.#lastPosition) {
        this.#lastPosition = position;
        this.expect.extend("position");
      }
    }
    super.willUpdate(changed);
  }

  #paint(): void {
    const shown = this.#shownPosition();
    const h = this.#windowHeight();
    const root = this.renderRoot;
    const slats = root.querySelector<HTMLElement>(".slats");
    const grip = root.querySelector<HTMLElement>(".grip");
    const big = root.querySelector<HTMLElement>(".big");
    const closed = ((100 - shown) / 100) * h;
    if (slats) slats.style.transform = `translateY(${closed}px)`;
    if (grip) grip.style.transform = `translateY(${closed}px)`;
    if (!big || !this.hass || this.#isDoor) return;
    const pending = this.#preview === undefined && this.expect.has("position");
    const text = `${pending ? "→ " : ""}${formatPercent(this.hass, shown)}`;
    if (big.textContent !== text) big.textContent = text;
    big.classList.toggle("pending", pending);
  }

  updated(): void {
    super.updated();
    this.#paint();
  }

  #word(hass: HomeAssistant): { text: string; pending: boolean } {
    const s = this.stateObj!;
    const lang = hass.locale?.language;
    const expecting = this.#moving && (this.expect.has("move") || this.expect.has("hold"));
    if (expecting && !MOVING.has(s.state)) return { text: t(lang, this.#moving!), pending: true };
    if (s.state === "opening") return { text: t(lang, "opening"), pending: false };
    if (s.state === "closing") return { text: t(lang, "closing"), pending: false };
    return { text: hass.formatEntityState ? hass.formatEntityState(s) : s.state, pending: false };
  }

  render() {
    const s = this.stateObj;
    const hass = this.hass;
    if (!s || !hass) return nothing;
    const lang = hass.locale?.language;
    const unavailable = s.state === "unavailable" || this.showsOffline;
    const door = this.#isDoor;
    const features = this.#features;
    const tilt = !door && features & (OPEN_TILT | CLOSE_TILT);
    const h = this.#windowHeight();
    const hold = door ? String(HOLD_MS) : undefined;
    const holding = door && this.expect.has("hold");
    const word = this.#word(hass);
    const holdButton = (action: "open" | "close", glyph: "up" | "down", label: string, feature: number) => {
      const done = holding && this.#held === action;
      return html`<button class="btn${done ? " done" : ""}" data-press=${action} data-hold=${hold ?? nothing} data-action=${action} ?disabled=${unavailable || !(features & feature) || holding}><i class="fill" style="--hold:${HOLD_MS}ms"></i>${icon(done ? "check" : glyph)}<span>${label}</span></button>`;
    };
    return html`<div class="wv-bg" style="position:absolute;inset:0"></div>
      ${this.header()}
      ${door
        ? html`<div class="door">${icon("garage", 48)}</div>`
        : html`<div class="win" style="height:${h}px" @pointerdown=${this.#down} @pointermove=${this.#dragMove} @pointerup=${this.#up} @pointercancel=${this.#up} @lostpointercapture=${this.#up}><div class="slats"></div>${features & SET_POSITION ? html`<div class="grip"></div>` : nothing}</div>`}
      ${door
        ? html`<div class="val" style="top:62px"><div class=${word.pending ? "pending" : ""} style="font-size:26px;font-weight:600">${word.text}</div></div>`
        : html`<div class="val"><div class="big"></div><div class="word${word.pending ? " pending" : ""}">${word.text}</div></div>`}
      <div class="col${door ? " short" : ""}" style="top:120px">
        ${holdButton("open", "up", t(lang, "open_action"), OPEN)}
        <button class="btn" data-press="stop" ?disabled=${unavailable || !(features & STOP)}>${icon("stop", 18)}<span>Stop</span></button>
        ${holdButton("close", "down", t(lang, "close_action"), CLOSE)}
      </div>
      ${tilt
        ? html`<div class="tilt"><button class="btn${this.expect.has("tilt") ? " pending" : ""}" data-press="tilt-open" ?disabled=${unavailable || !(features & OPEN_TILT)} aria-label=${t(lang, "tilt")}>${icon("up", 18)}</button><button class="btn${this.expect.has("tilt") ? " pending" : ""}" data-press="tilt-close" ?disabled=${unavailable || !(features & CLOSE_TILT)} aria-label=${t(lang, "tilt")}>${icon("down", 18)}</button></div><div class="tcap">${t(lang, "tilt")}</div>`
        : nothing}
      ${door ? html`<div class="hint" style="position:absolute;left:160px;right:16px;top:298px;font-size:13px;color:var(--wv-text-2);text-align:center">${t(lang, "hold")}</div>` : nothing}`;
  }
}
