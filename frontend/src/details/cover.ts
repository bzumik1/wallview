import { css, html, nothing } from "lit";
import { percent as formatPercent } from "../fmt";
import type { HomeAssistant } from "../hass";
import { t } from "../i18n";
import { icon } from "../icons";
import { HOLD_MS, SLOP, WallViewDetail } from "./shared";

const SET_POSITION = 4;
const OPEN_TILT = 16;
const CLOSE_TILT = 32;
const DOOR_CLASSES = new Set(["garage", "gate", "door"]);
const WINDOW_HEIGHT = 240;

export class WallViewCoverDetail extends WallViewDetail {
  static styles = [
    ...WallViewDetail.styles,
    css`
      .win{position:absolute;left:16px;top:60px;width:128px;border-radius:16px;border:1px solid var(--wv-card-line);background:linear-gradient(180deg,#1e3a5f,#2563eb 140%);overflow:hidden;touch-action:none}
      .slats{position:absolute;left:0;right:0;top:-240px;height:240px;background:repeating-linear-gradient(180deg,#cbd5e1 0 7px,#94a3b8 7px 9px);will-change:transform}
      .grip{position:absolute;left:44px;width:40px;height:6px;border-radius:3px;background:#f8fafc;top:-3px;box-shadow:0 0 0 4px rgba(15,23,42,.35);will-change:transform}
      .door{position:absolute;left:16px;top:60px;width:128px;height:240px;border-radius:16px;border:1px solid var(--wv-card-line);display:grid;place-items:center;color:var(--wv-text-2);background:var(--wv-card)}
      .val{position:absolute;left:160px;top:50px}
      .big{font-size:44px;font-weight:600;letter-spacing:-1px;line-height:48px}
      .word{font-size:16px;color:var(--wv-text-2)}
      .col{position:absolute;left:160px;right:16px;display:flex;flex-direction:column;gap:6px}
      .col .btn{height:56px}
      .col.short .btn{height:54px}
      .tilt{position:absolute;left:16px;width:128px;top:256px;height:44px;display:grid;grid-template-columns:1fr 1fr;gap:8px}
      .tilt .btn{height:44px;border-radius:14px}
    `,
  ];

  private preview?: number;
  private drag?: { pointer: number; y: number; start: number; moved: boolean };

  private get isDoor(): boolean {
    return DOOR_CLASSES.has(String(this.stateObj?.attributes.device_class ?? ""));
  }

  private get features(): number {
    return Number(this.stateObj?.attributes.supported_features ?? 0);
  }

  private call(service: string, data: Record<string, unknown> = {}): void {
    const s = this.stateObj;
    if (!s || !this.hass || this.disconnected) return;
    this.hass.callService("cover", service, data, { entity_id: s.entity_id });
  }

  protected onPress(action: string): void {
    if (this.isDoor && action !== "stop") return;
    if (action === "open") this.call("open_cover");
    if (action === "close") this.call("close_cover");
    if (action === "stop") this.call("stop_cover");
    if (action === "tilt-open") this.call("open_cover_tilt");
    if (action === "tilt-close") this.call("close_cover_tilt");
  }

  protected onHold(action: string): void {
    if (!this.isDoor) return;
    if (action === "open") this.call("open_cover");
    if (action === "close") this.call("close_cover");
  }

  private windowHeight(): number {
    return this.features & (OPEN_TILT | CLOSE_TILT) ? 188 : WINDOW_HEIGHT;
  }

  private down = (event: PointerEvent): void => {
    if (!event.isPrimary || this.disconnected || !(this.features & SET_POSITION)) return;
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    this.drag = { pointer: event.pointerId, y: event.clientY, start: this.position(), moved: false };
  };

  private move = (event: PointerEvent): void => {
    const d = this.drag;
    if (!d || event.pointerId !== d.pointer) return;
    if (!d.moved && Math.abs(event.clientY - d.y) <= SLOP) return;
    d.moved = true;
    const height = (event.currentTarget as HTMLElement).getBoundingClientRect().height || this.windowHeight();
    this.preview = Math.max(0, Math.min(100, Math.round(d.start - ((event.clientY - d.y) / height) * 100)));
    this.paint();
  };

  private up = (event: PointerEvent): void => {
    const d = this.drag;
    if (!d || event.pointerId !== d.pointer) return;
    this.drag = undefined;
    if (d.moved && this.preview !== undefined) this.call("set_cover_position", { position: this.preview });
    window.setTimeout(() => {
      this.preview = undefined;
      this.requestUpdate();
    }, 1500);
  };

  private position(): number {
    const s = this.stateObj;
    const p = s?.attributes.current_position;
    if (typeof p === "number") return p;
    return s?.state === "open" ? 100 : 0;
  }

  private paint(): void {
    const shown = this.preview ?? this.position();
    const h = this.windowHeight();
    const slats = this.renderRoot.querySelector<HTMLElement>(".slats");
    const grip = this.renderRoot.querySelector<HTMLElement>(".grip");
    const big = this.renderRoot.querySelector<HTMLElement>(".big");
    const closed = ((100 - shown) / 100) * h;
    if (slats) slats.style.transform = `translateY(${closed}px)`;
    if (grip) grip.style.transform = `translateY(${closed}px)`;
    if (big && this.hass && !this.isDoor) big.textContent = formatPercent(this.hass, shown);
  }

  updated(): void {
    this.paint();
  }

  private word(hass: HomeAssistant): string {
    const s = this.stateObj!;
    const lang = hass.locale?.language;
    if (s.state === "opening") return t(lang, "opening");
    if (s.state === "closing") return t(lang, "closing");
    return hass.formatEntityState ? hass.formatEntityState(s) : s.state;
  }

  render() {
    const s = this.stateObj;
    const hass = this.hass;
    if (!s || !hass) return nothing;
    const lang = hass.locale?.language;
    const unavailable = s.state === "unavailable" || this.disconnected;
    const door = this.isDoor;
    const tilt = !door && this.features & (OPEN_TILT | CLOSE_TILT);
    const h = this.windowHeight();
    const hold = door ? String(HOLD_MS) : undefined;
    const top = 120;
    return html`<div class="wv-bg" style="position:absolute;inset:0"></div>
      ${this.header()}
      ${door
        ? html`<div class="door">${icon("garage", 48)}</div>`
        : html`<div class="win" style="height:${h}px" @pointerdown=${this.down} @pointermove=${this.move} @pointerup=${this.up} @pointercancel=${this.up}><div class="slats"></div>${this.features & SET_POSITION ? html`<div class="grip"></div>` : nothing}</div>`}
      ${door
        ? html`<div class="val" style="top:62px"><div style="font-size:26px;font-weight:600">${this.word(hass)}</div></div>`
        : html`<div class="val"><div class="big">${formatPercent(hass, this.position())}</div><div class="word">${this.word(hass)}</div></div>`}
      <div class="col${door ? " short" : ""}" style="top:${top}px">
        <button class="btn" data-press="open" data-hold=${hold ?? nothing} data-action="open" ?disabled=${unavailable}><i class="fill" style="--hold:${HOLD_MS}ms"></i>${icon("up")}<span>${t(lang, "open_action")}</span></button>
        <button class="btn" data-press="stop" ?disabled=${unavailable}>${icon("stop", 18)}<span>Stop</span></button>
        <button class="btn" data-press="close" data-hold=${hold ?? nothing} data-action="close" ?disabled=${unavailable}><i class="fill" style="--hold:${HOLD_MS}ms"></i>${icon("down")}<span>${t(lang, "close_action")}</span></button>
      </div>
      ${tilt
        ? html`<div class="tilt"><button class="btn" data-press="tilt-open" ?disabled=${unavailable} aria-label=${t(lang, "tilt")}>${icon("up", 18)}</button><button class="btn" data-press="tilt-close" ?disabled=${unavailable} aria-label=${t(lang, "tilt")}>${icon("down", 18)}</button></div>`
        : nothing}
      ${door ? html`<div style="position:absolute;left:160px;right:16px;top:298px;font-size:13px;color:var(--wv-text-2);text-align:center">${t(lang, "hold")}</div>` : nothing}`;
  }
}
