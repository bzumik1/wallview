import { css, html, nothing, type PropertyValues } from "lit";
import { icon } from "../icons";
import { ECHO_IGNORE_MS, SLOP, Throttle, WallViewDetail } from "./shared";

const PAUSE = 1;
const PLAY = 16384;
const STOP = 4096;
const PREVIOUS = 16;
const NEXT = 32;
const VOLUME_SET = 4;
const TURN_ON = 128;
const TURN_OFF = 256;
const TRACK_DP = 244;
const VOLUME_STEP = 0.05;

export const mediaPosition = (attributes: Record<string, unknown>, playing: boolean, now = Date.now()): number | undefined => {
  const position = attributes.media_position;
  if (typeof position !== "number") return undefined;
  const updated = Date.parse(String(attributes.media_position_updated_at ?? ""));
  const elapsed = playing && Number.isFinite(updated) ? (now - updated) / 1000 : 0;
  const duration = Number(attributes.media_duration);
  const value = position + elapsed;
  return Number.isFinite(duration) && duration > 0 ? Math.min(duration, value) : value;
};

const clock = (seconds: number): string => {
  const s = Math.max(0, Math.floor(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
};

export class WallViewMediaDetail extends WallViewDetail {
  static styles = [
    ...WallViewDetail.styles,
    css`
      .art{position:absolute;left:16px;top:56px;width:116px;height:116px;border-radius:18px;object-fit:cover;background:linear-gradient(135deg,#7c3aed,#312e81)}
      .trk{position:absolute;left:146px;right:14px;top:58px;height:80px;display:flex;flex-direction:column}
      .tt{font-size:18px;font-weight:600;line-height:22px;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden}
      .ta{font-size:14px;color:var(--wv-text-2);margin-top:4px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
      .prog{position:absolute;left:146px;right:16px;top:136px}
      .prog .b{height:4px;border-radius:2px;background:rgba(var(--wv-neutral-rgb),.25);overflow:hidden}
      .prog .b i{display:block;width:100%;height:100%;background:var(--wv-text);transform-origin:0 0}
      .prog .tm{display:flex;justify-content:space-between;font-size:13px;color:var(--wv-text-2);margin-top:6px}
      .ctl{position:absolute;left:0;right:0;top:184px;height:72px;display:flex;align-items:center;justify-content:center;gap:24px}
      .ctl .p{width:72px;height:72px;border-radius:36px;display:grid;place-items:center;background:var(--wv-text);color:var(--wv-surface);position:relative;border:0}
      .ctl .s{width:56px;height:56px;border-radius:28px;display:grid;place-items:center;background:rgba(var(--wv-neutral-rgb),.14);color:var(--wv-text);position:relative;border:0}
      .vol{position:absolute;left:6px;right:16px;top:264px;height:48px;display:flex;align-items:center;gap:6px;touch-action:none}
      .vol .tr{flex:1;height:6px;border-radius:3px;background:rgba(var(--wv-neutral-rgb),.25);position:relative}
      .vol .tr i{position:absolute;left:0;top:0;bottom:0;width:100%;border-radius:3px;background:linear-gradient(90deg,var(--wv-primary),var(--wv-primary-light));transform-origin:0 0;will-change:transform}
      .vol .tr b{position:absolute;left:-14px;top:-11px;width:28px;height:28px;border-radius:14px;background:#fff;will-change:transform}
      .vol .n{font-size:16px;font-weight:500;color:var(--wv-text-2);width:32px;text-align:right}
    `,
  ];

  private volume?: number;
  private drag?: { pointer: number; x: number; start: number; moved: boolean; width: number };
  private throttle = new Throttle();
  private ticker = 0;

  private play?: "playing" | "paused";
  private power?: "on" | "off";

  connectedCallback(): void {
    super.connectedCallback();
    this.syncTicker();
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.syncTicker();
  }

  protected activeChanged(): void {
    this.syncTicker();
  }

  private syncTicker(): void {
    const run = this.isConnected && (this.overlay ? this.active : true);
    if (run && !this.ticker) this.ticker = window.setInterval(() => this.tickProgress(), 1000);
    if (!run && this.ticker) {
      window.clearInterval(this.ticker);
      this.ticker = 0;
    }
  }

  private tickProgress(): void {
    const s = this.stateObj;
    if (!s || s.state !== "playing" || document.hidden) return;
    this.paintProgress();
  }

  protected flushPending(): void {
    if (this.drag && !this.isConnected) this.resetVolume();
    else this.throttle.settle();
  }

  protected resetState(): void {
    super.resetState();
    this.resetVolume();
    this.play = undefined;
    this.power = undefined;
  }

  private resetVolume(): void {
    this.throttle.cancel();
    this.volume = undefined;
    this.drag = undefined;
    this.ignoreUntil = 0;
  }

  private shownPlaying(state: string): boolean {
    return this.expect.has("play") ? this.play === "playing" : state === "playing";
  }

  private shownOn(state: string): boolean {
    return this.expect.has("power") ? this.power === "on" : state !== "off";
  }

  private features(): number {
    return Number(this.stateObj?.attributes.supported_features ?? 0);
  }

  protected onPress(action: string): void {
    const s = this.stateObj;
    const hass = this.hass;
    if (!s || !hass || this.disconnected || s.state === "unavailable") return;
    const id = s.entity_id;
    const call = (service: string, key?: string) => hass.callService("media_player", service, {}, { entity_id: id }).catch(() => key && this.expect.fail(key));
    if (action === "play") {
      const next = this.shownPlaying(s.state) ? "paused" : "playing";
      const stop = next === "paused" && !(this.features() & PAUSE);
      this.play = next;
      this.expect.set("play", (h) => (next === "playing" ? h.states[id]?.state === "playing" : h.states[id]?.state !== "playing"));
      call(next === "playing" ? "media_play" : stop ? "media_stop" : "media_pause", "play");
    }
    if (action === "prev") call("media_previous_track");
    if (action === "next") call("media_next_track");
    if (action === "power") {
      const next = this.shownOn(s.state) ? "off" : "on";
      this.power = next;
      this.expect.set("power", (h) => (next === "off" ? h.states[id]?.state === "off" : h.states[id]?.state !== "off"));
      call(next === "on" ? "turn_on" : "turn_off", "power");
    }
  }

  private currentVolume(): number {
    return Number(this.stateObj?.attributes.volume_level ?? 0);
  }

  protected willUpdate(changed: PropertyValues): void {
    super.willUpdate(changed);
    if (this.inactive || !(this.features() & VOLUME_SET)) this.resetVolume();
    else if (!this.drag && Date.now() >= this.ignoreUntil) this.volume = undefined;
  }

  private track(): HTMLElement | null {
    return this.renderRoot.querySelector<HTMLElement>(".tr");
  }

  private down = (event: PointerEvent): void => {
    if (!event.isPrimary || this.inactive || !(this.features() & VOLUME_SET)) return;
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    this.drag = { pointer: event.pointerId, x: event.clientX, start: this.volume ?? this.currentVolume(), moved: false, width: this.track()?.getBoundingClientRect().width || TRACK_DP };
  };

  private move = (event: PointerEvent): void => {
    const d = this.drag;
    if (!d || event.pointerId !== d.pointer) return;
    if (!d.moved && Math.abs(event.clientX - d.x) <= SLOP) return;
    d.moved = true;
    this.volume = Math.max(0, Math.min(1, d.start + (event.clientX - d.x) / d.width));
    this.paintVolume();
    this.throttle.run(() => this.sendVolume());
  };

  private end = (event: PointerEvent): void => {
    const d = this.drag;
    if (!d || event.pointerId !== d.pointer) return;
    if (event.type !== "pointerup") {
      this.resetVolume();
      this.paintVolume();
      return;
    }
    this.drag = undefined;
    if (!d.moved) {
      const track = this.track()?.getBoundingClientRect();
      const touch = track ? (event.clientX - track.left) / track.width : d.start;
      this.volume = Math.max(0, Math.min(1, d.start + (touch > d.start ? VOLUME_STEP : -VOLUME_STEP)));
      this.paintVolume();
    }
    this.throttle.flush(() => this.sendVolume());
  };

  private sendVolume(): void {
    const s = this.stateObj;
    if (this.dropIfInactive()) return;
    if (!s || !this.hass || this.volume === undefined || !(this.features() & VOLUME_SET)) return;
    this.ignoreUntil = Date.now() + ECHO_IGNORE_MS;
    this.hass.callService("media_player", "volume_set", { volume_level: Math.round(this.volume * 100) / 100 }, { entity_id: s.entity_id });
  }

  private paintVolume(): void {
    const v = this.volume ?? this.currentVolume();
    const track = this.track();
    const fill = track?.querySelector("i");
    const knob = track?.querySelector("b");
    const n = this.renderRoot.querySelector<HTMLElement>(".vol .n");
    const width = track?.clientWidth || TRACK_DP;
    if (fill) fill.style.transform = `scaleX(${v})`;
    if (knob) knob.style.transform = `translateX(${v * width}px)`;
    const text = String(Math.round(v * 100));
    if (n && n.textContent !== text) n.textContent = text;
  }

  private paintProgress(): void {
    const s = this.stateObj;
    if (!s) return;
    const position = mediaPosition(s.attributes, s.state === "playing");
    const duration = Number(s.attributes.media_duration);
    const bar = this.renderRoot.querySelector<HTMLElement>(".prog .b i");
    const now = this.renderRoot.querySelector<HTMLElement>(".prog .now");
    if (position === undefined || !Number.isFinite(duration) || duration <= 0) return;
    if (bar) bar.style.transform = `scaleX(${position / duration})`;
    const text = clock(position);
    if (now && now.textContent !== text) now.textContent = text;
  }

  updated(): void {
    this.paintVolume();
    this.paintProgress();
  }

  render() {
    const s = this.stateObj;
    const hass = this.hass;
    if (!s || !hass) return nothing;
    const a = s.attributes;
    const features = this.features();
    const local = a.entity_picture_local;
    const picture = typeof local === "string" && local ? local : typeof a.entity_picture === "string" ? a.entity_picture : undefined;
    const duration = Number(a.media_duration);
    const playing = this.shownPlaying(s.state);
    const on = this.shownOn(s.state);
    const source = String(a.app_name ?? a.source ?? "");
    const powerable = features & (TURN_ON | TURN_OFF);
    return html`<div class="wv-bg" style="position:absolute;inset:0"></div>
      ${this.header(powerable ? html`<button class="power${on ? " on" : ""}${this.expect.has("power") ? " pending" : ""}" data-press="power" aria-label="power">${icon("power")}</button>` : nothing, [this.config.area, source].filter(Boolean).join(" · "))}
      ${picture ? html`<img class="art" src=${picture} decoding="async" draggable="false" alt="" />` : html`<div class="art"></div>`}
      <div class="trk"><div class="tt">${String(a.media_title ?? "")}</div><div class="ta">${[a.media_artist, a.media_album_name].filter(Boolean).join(" · ")}</div></div>
      ${Number.isFinite(duration) && duration > 0 ? html`<div class="prog"><div class="b"><i style="transform:scaleX(0)"></i></div><div class="tm"><span class="now"></span><span>${clock(duration)}</span></div></div>` : nothing}
      <div class="ctl">
        <button class="s" data-press="prev" ?disabled=${!(features & PREVIOUS)} aria-label="previous">${icon("prev")}</button>
        <button class="p${this.expect.has("play") ? " pending" : ""}" data-press="play" ?disabled=${!(features & (playing ? PAUSE | STOP : PLAY))} aria-label="play">${icon(playing ? (features & PAUSE ? "pause" : "stopf") : "play", 30)}</button>
        <button class="s" data-press="next" ?disabled=${!(features & NEXT)} aria-label="next">${icon("next")}</button>
      </div>
      ${features & VOLUME_SET
        ? html`<div class="vol" @pointerdown=${this.down} @pointermove=${this.move} @pointerup=${this.end} @pointercancel=${this.end} @lostpointercapture=${this.end}><div class="back" style="width:44px;height:44px;display:grid;place-items:center">${icon("vol")}</div><div class="tr"><i></i><b></b></div><div class="n"></div></div>`
        : nothing}`;
  }
}
