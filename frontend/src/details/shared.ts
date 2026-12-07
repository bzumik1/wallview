import { css, html, LitElement, nothing, type PropertyValues, type TemplateResult, unsafeCSS } from "lit";
import type { HassEntity, HomeAssistant } from "../hass";
import { t } from "../i18n";
import { icon, type IconName } from "../icons";
import { entityName } from "../names";
import { PressController } from "../press";
import { background, disabledOpacity, tokens } from "../tokens";

export const SEND_INTERVAL_MS = 250;
export const ECHO_IGNORE_MS = 1000;
export const HOLD_MS = 1500;
export const SLOP = 10;
export const CONFIRM_MS = 5000;
export const FAILED_SHOWN_MS = 4000;

export interface DetailConfig {
  type?: string;
  entity: string;
  entities?: string[];
  name?: string;
  area?: string;
}

export class Throttle {
  private last = 0;
  private timer = 0;
  private next?: () => void;

  run(fn: () => void): void {
    const wait = this.last + SEND_INTERVAL_MS - Date.now();
    if (wait <= 0) {
      this.last = Date.now();
      fn();
      return;
    }
    this.next = fn;
    if (!this.timer)
      this.timer = window.setTimeout(() => {
        this.timer = 0;
        this.last = Date.now();
        this.next?.();
        this.next = undefined;
      }, wait);
  }

  flush(fn: () => void): void {
    window.clearTimeout(this.timer);
    this.timer = 0;
    this.next = undefined;
    this.last = Date.now();
    fn();
  }

  settle(): void {
    const next = this.next;
    this.cancel();
    next?.();
  }

  cancel(): void {
    window.clearTimeout(this.timer);
    this.timer = 0;
    this.next = undefined;
  }
}

interface Expected {
  expected: (hass: HomeAssistant) => boolean;
  timer: number;
  ms: number;
  unchanged?: () => boolean;
}

export class Expect {
  private items = new Map<string, Expected>();
  private failedUntil = 0;
  private failedTimer = 0;
  private failedExpected?: (hass: HomeAssistant) => boolean;

  constructor(private readonly update: () => void) {}

  set(key: string, expected: (hass: HomeAssistant) => boolean, ms = CONFIRM_MS, unchanged?: () => boolean): void {
    window.clearTimeout(this.items.get(key)?.timer);
    this.clearFailure();
    this.items.set(key, { expected, ms, unchanged, timer: window.setTimeout(() => this.expire(key), ms) });
    this.update();
  }

  extend(key: string): void {
    const item = this.items.get(key);
    if (!item) return;
    window.clearTimeout(item.timer);
    item.timer = window.setTimeout(() => this.expire(key), item.ms);
  }

  private expire(key: string): void {
    const item = this.items.get(key);
    if (!item?.unchanged?.()) return this.fail(key);
    this.items.delete(key);
    this.update();
  }

  fail(key: string): void {
    const item = this.items.get(key);
    if (!item) return;
    window.clearTimeout(item.timer);
    this.items.delete(key);
    this.failedExpected = item.expected;
    this.failedUntil = Date.now() + FAILED_SHOWN_MS;
    window.clearTimeout(this.failedTimer);
    this.failedTimer = window.setTimeout(() => this.update(), FAILED_SHOWN_MS);
    this.update();
  }

  check(hass: HomeAssistant): void {
    for (const [key, item] of this.items)
      if (item.expected(hass)) {
        window.clearTimeout(item.timer);
        this.items.delete(key);
      }
    if (this.failedExpected?.(hass)) this.clearFailure();
  }

  has(key: string): boolean {
    return this.items.has(key);
  }

  drop(...keys: string[]): void {
    let dropped = false;
    for (const key of keys) {
      window.clearTimeout(this.items.get(key)?.timer);
      dropped = this.items.delete(key) || dropped;
    }
    if (dropped) this.update();
  }

  get failed(): boolean {
    return Date.now() < this.failedUntil;
  }

  clear(): void {
    for (const item of this.items.values()) window.clearTimeout(item.timer);
    this.items.clear();
    this.clearFailure();
  }

  private clearFailure(): void {
    window.clearTimeout(this.failedTimer);
    this.failedUntil = 0;
    this.failedExpected = undefined;
  }
}

export class HoldController {
  private timer = 0;
  private target?: HTMLElement;
  private x = 0;
  private y = 0;

  constructor(
    private readonly host: HTMLElement,
    private readonly done: (target: HTMLElement) => void,
    private readonly allowed: (target: HTMLElement) => boolean,
  ) {}

  attach(): void {
    this.host.addEventListener("pointerdown", this.down);
    this.host.addEventListener("pointermove", this.move);
    this.host.addEventListener("pointerup", this.cancel);
    this.host.addEventListener("pointercancel", this.cancel);
    this.host.addEventListener("pointerleave", this.cancel);
  }

  detach(): void {
    this.host.removeEventListener("pointerdown", this.down);
    this.host.removeEventListener("pointermove", this.move);
    this.host.removeEventListener("pointerup", this.cancel);
    this.host.removeEventListener("pointercancel", this.cancel);
    this.host.removeEventListener("pointerleave", this.cancel);
    this.cancel();
  }

  private down = (event: PointerEvent): void => {
    if (!event.isPrimary || this.target) return;
    const target = event.composedPath().find((n) => n instanceof HTMLElement && n.dataset.hold) as HTMLElement | undefined;
    if (!target || target.hasAttribute("disabled") || !this.allowed(target)) return;
    this.target = target;
    this.x = event.clientX;
    this.y = event.clientY;
    target.toggleAttribute("data-holding", true);
    this.timer = window.setTimeout(() => {
      const t = this.target;
      this.reset();
      if (t) this.done(t);
    }, Number(target.dataset.hold) || HOLD_MS);
  };

  private move = (event: PointerEvent): void => {
    if (this.target && Math.hypot(event.clientX - this.x, event.clientY - this.y) > SLOP) this.cancel();
  };

  private cancel = (): void => this.reset();

  private reset(): void {
    window.clearTimeout(this.timer);
    this.target?.removeAttribute("data-holding");
    this.target = undefined;
  }
}

const INACTIVE_CONTROLS = ".btn,.chip,.round,.power,.cbtn,.sw,.mode,.row,.r,.pill,.dial,.win,.door,.ctl,.vol,.art,.trk,.prog,.val,.state,.target,.vals,.tcap,.hint";

const whenInactive = (selector: string) => unsafeCSS([":host([offline])", ":host([unavailable])"].map((host) => `${host} ${selector}`).join(","));

export const detailStyles = css`
  :host{position:absolute;inset:0;display:block;overflow:hidden;isolation:isolate}
  .bar{position:absolute;left:0;right:0;top:8px;height:44px;display:flex;align-items:center;gap:4px;padding:0 8px 0 2px;z-index:1;pointer-events:none}
  .bar button{pointer-events:auto}
  .bar.solo{padding-left:16px}
  .back,.round,.power{width:44px;height:44px;border-radius:22px;display:grid;place-items:center;flex:none;color:var(--wv-text);background:none;border:0;padding:0;position:relative;font:inherit}
  .power{background:rgba(var(--wv-neutral-rgb),.12);border:1px solid var(--wv-card-line)}
  .power.on{background:rgba(var(--wv-warm-rgb),.2);border-color:rgba(var(--wv-warm-rgb),.45);color:var(--wv-warm)}
  .t2{flex:1;min-width:0;line-height:1.2}
  .t2 .title{display:block;font-size:18px;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .t2 .st{font-size:13px;color:var(--wv-text-2);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .t2 .st.warn{color:var(--wv-warning)}
  .btn{position:relative;overflow:hidden;border-radius:18px;background:rgba(var(--wv-neutral-rgb),.14);border:1px solid var(--wv-card-line);display:flex;align-items:center;justify-content:center;gap:8px;font:inherit;font-size:16px;font-weight:600;color:var(--wv-text);padding:0}
  .btn .fill,.pill .fill{position:absolute;left:0;top:0;bottom:0;width:100%;background:rgba(var(--wv-primary-rgb),.45);transform-origin:0 0;transform:scaleX(0)}
  [data-holding] .fill{animation:hold var(--hold,1500ms) linear forwards;will-change:transform}
  .btn.done .fill{transform:none}
  .btn.done[disabled]{opacity:1}
  @keyframes hold{to{transform:scaleX(1)}}
  .btn>:not(.fill){position:relative}
  .chip{height:44px;border-radius:22px;background:var(--wv-card);border:1px solid var(--wv-card-line);display:flex;align-items:center;justify-content:center;gap:6px;font-size:14px;font-weight:500;white-space:nowrap;position:relative;overflow:hidden;color:var(--wv-text)}
  .chip.on{border:1.5px solid var(--wv-primary);background:rgba(var(--wv-primary-rgb),.16)}
  .v{display:flex;align-items:center;gap:6px;font-size:16px;font-weight:500;color:var(--wv-primary-light)}
  .v span{color:var(--wv-text)}
  .pending:not([disabled]){opacity:.6}
  .warn{color:var(--wv-warning)}
  [data-pressed]::after{content:"";position:absolute;inset:0;border-radius:inherit;background:var(--wv-pressed);pointer-events:none}
  ${whenInactive(`:is(${INACTIVE_CONTROLS})`)}{opacity:${disabledOpacity};pointer-events:none}
  ${whenInactive(`:is(${INACTIVE_CONTROLS}) :is(${INACTIVE_CONTROLS},[disabled],.pending)`)}{opacity:1}
`;

const sameTarget = (a: DetailConfig, b: DetailConfig): boolean => a.entity === b.entity && (a.entities ?? []).join() === (b.entities ?? []).join();

export abstract class WallViewDetail<C extends DetailConfig = DetailConfig> extends LitElement {
  static styles = [tokens, background, detailStyles];
  static get properties() {
    return { hass: { attribute: false } };
  }

  hass?: HomeAssistant;
  config!: C;
  overlay = false;
  aggregate = false;
  protected failureInHeader = true;
  protected expect = new Expect(() => this.requestUpdate());
  private isActive = false;
  private isOffline = false;
  protected ignoreUntil = 0;
  private press = new PressController(this, {
    tap: (target) => this.tap(target),
    pressed: (target, on) => target.toggleAttribute("data-pressed", on && this.answers(target)),
  });
  private hold = new HoldController(
    this,
    (target) => {
      if (!this.inactive) this.onHold(target.dataset.action ?? "", target);
    },
    (target) => this.answers(target),
  );

  connectedCallback(): void {
    super.connectedCallback();
    this.press.attach();
    this.hold.attach();
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.press.detach();
    this.hold.detach();
    this.flushPending();
  }

  get offline(): boolean {
    return this.isOffline;
  }

  set offline(offline: boolean) {
    if (offline === this.isOffline) return;
    this.isOffline = offline;
    this.toggleAttribute("offline", offline);
    this.requestUpdate();
  }

  protected get active(): boolean {
    return this.isActive;
  }

  setActive(active: boolean): void {
    if (active === this.isActive) return;
    this.isActive = active;
    this.activeChanged();
  }

  protected activeChanged(): void {}

  entities(): readonly string[] {
    return [this.config.entity, ...(this.config.entities ?? [])].filter(Boolean);
  }

  receive(hass: HomeAssistant): void {
    if (this.hass !== hass) this.hass = hass;
  }

  private tap(target: HTMLElement): void {
    const action = target.dataset.press ?? "";
    if (action === "back") return this.close();
    if (!this.answers(target)) return;
    this.onPress(action, target);
  }

  private answers(target: HTMLElement): boolean {
    return !this.inactive || target.hasAttribute("data-nav");
  }

  protected onPress(_action: string, _target: HTMLElement): void {}

  protected onHold(_action: string, _target: HTMLElement): void {}

  protected flushPending(): void {}

  protected resetState(): void {
    this.expect.clear();
  }

  setConfig(config: C): void {
    if (!config?.entity && !config?.entities?.length) throw new Error("entity is required");
    if (this.config && !sameTarget(this.config, config)) {
      this.flushPending();
      this.resetState();
    }
    this.config = config;
    this.requestUpdate();
  }

  protected willUpdate(changed: PropertyValues): void {
    super.willUpdate(changed);
    if (this.hass) this.expect.check(this.hass);
    this.toggleAttribute("unavailable", this.unavailable);
    if (!this.overlay) this.toggleAttribute("offline", this.disconnected);
  }

  getCardSize(): number {
    return 6;
  }

  getGridOptions(): Record<string, number> {
    return { columns: 12, rows: 6, min_columns: 6, min_rows: 6 };
  }

  protected get stateObj(): HassEntity | undefined {
    return this.hass?.states[this.config?.entity];
  }

  protected get disconnected(): boolean {
    return this.hass?.connected === false;
  }

  protected get unavailable(): boolean {
    return this.stateObj?.state === "unavailable";
  }

  protected get showsOffline(): boolean {
    return this.overlay ? this.offline : this.disconnected;
  }

  protected get inactive(): boolean {
    return this.disconnected || this.unavailable;
  }

  protected dropIfInactive(...keys: string[]): boolean {
    if (!this.inactive) return false;
    this.ignoreUntil = 0;
    this.expect.drop(...keys);
    this.requestUpdate();
    return true;
  }

  protected close(): void {
    this.dispatchEvent(new CustomEvent("wallview-close", { bubbles: true, composed: true }));
  }

  protected bar(title: unknown, subtitle: unknown, extra: TemplateResult | typeof nothing = nothing, glyph: IconName = "back", action: string | undefined = this.overlay ? "back" : undefined): TemplateResult {
    const lang = this.hass?.locale?.language;
    const warning = this.showsOffline ? t(lang, "connecting") : this.failureInHeader && this.expect.failed ? t(lang, "not_responding") : undefined;
    const back = action ? html`<button class="back" data-press=${action} data-nav aria-label=${glyph === "close" ? "close" : "back"}>${icon(glyph)}</button>` : nothing;
    return html`<div class="bar${action ? "" : " solo"}">${back}<div class="t2"><span class="title">${title}</span><div class="st${warning ? " warn" : ""}">${warning ?? subtitle}</div></div>${extra}</div>`;
  }

  protected header(extra: TemplateResult | typeof nothing = nothing, subtitle?: string): TemplateResult {
    const s = this.stateObj;
    const name = this.config.name ?? (s && this.hass ? entityName(this.hass, s, this.config.area) : this.config.entity);
    return this.bar(name, subtitle ?? this.config.area ?? "", extra);
  }
}

export const percent = (value: number): number => Math.max(0, Math.min(100, Math.round(value)));
