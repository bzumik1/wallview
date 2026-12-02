import { css, html, LitElement, nothing, type TemplateResult } from "lit";
import type { HassEntity, HomeAssistant } from "../hass";
import { icon } from "../icons";
import { entityName } from "../names";
import { PressController } from "../press";
import { background, tokens } from "../tokens";

export const SEND_INTERVAL_MS = 250;
export const ECHO_IGNORE_MS = 1000;
export const HOLD_MS = 1500;
export const SLOP = 10;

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
}

export class HoldController {
  private timer = 0;
  private target?: HTMLElement;
  private x = 0;
  private y = 0;

  constructor(private readonly host: HTMLElement, private readonly done: (target: HTMLElement) => void) {}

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
    if (!target || target.hasAttribute("disabled")) return;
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

export const detailStyles = css`
  :host{position:absolute;inset:0;display:block;overflow:hidden}
  .bar{position:absolute;left:0;right:0;top:0;height:52px;display:flex;align-items:center;gap:4px;padding:0 8px 0 2px}
  .back,.round,.power{width:44px;height:44px;border-radius:22px;display:grid;place-items:center;flex:none;color:var(--wv-text);background:none;border:0;padding:0;position:relative;font:inherit}
  .power{background:rgba(148,163,184,.12);border:1px solid var(--wv-card-line)}
  .power.on{background:rgba(251,191,36,.2);border-color:rgba(251,191,36,.45);color:var(--wv-warm)}
  .t2{flex:1;min-width:0;line-height:1.2}
  .t2 .title{display:block;font-size:18px;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .t2 .st{font-size:13px;color:var(--wv-text-2);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .btn{position:relative;overflow:hidden;border-radius:18px;background:rgba(148,163,184,.14);border:1px solid var(--wv-card-line);display:flex;align-items:center;justify-content:center;gap:8px;font:inherit;font-size:16px;font-weight:600;color:var(--wv-text);padding:0}
  .btn[disabled]{opacity:.45}
  .btn .fill,.pill .fill{position:absolute;left:0;top:0;bottom:0;width:100%;background:rgba(10,132,255,.45);transform-origin:0 0;transform:scaleX(0)}
  [data-holding] .fill{animation:hold var(--hold,1500ms) linear forwards;will-change:transform}
  @keyframes hold{to{transform:scaleX(1)}}
  .btn>:not(.fill){position:relative}
  .chip{height:44px;border-radius:22px;background:var(--wv-card);border:1px solid var(--wv-card-line);display:flex;align-items:center;justify-content:center;gap:6px;font-size:14px;font-weight:500;white-space:nowrap;position:relative;overflow:hidden;color:var(--wv-text)}
  .chip.on{border:1.5px solid var(--wv-primary);background:rgba(10,132,255,.16)}
  .v{display:flex;align-items:center;gap:6px;font-size:16px;font-weight:500;color:var(--wv-primary-light)}
  .v span{color:var(--wv-text)}
  .pending{opacity:.6}
  .warn{color:var(--wv-warning)}
  [data-pressed]::after{content:"";position:absolute;inset:0;border-radius:inherit;background:rgba(255,255,255,.08);pointer-events:none}
`;

export abstract class WallViewDetail<C extends DetailConfig = DetailConfig> extends LitElement {
  static styles = [tokens, background, detailStyles];
  static get properties() {
    return { hass: { attribute: false } };
  }

  hass?: HomeAssistant;
  config!: C;
  private press = new PressController(this, {
    tap: (target) => (target.dataset.press === "back" ? this.close() : this.onPress(target.dataset.press ?? "", target)),
    pressed: (target, on) => target.toggleAttribute("data-pressed", on),
  });
  private hold = new HoldController(this, (target) => this.onHold(target.dataset.action ?? "", target));

  connectedCallback(): void {
    super.connectedCallback();
    this.press.attach();
    this.hold.attach();
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.press.detach();
    this.hold.detach();
  }

  entities(): readonly string[] {
    return [this.config.entity, ...(this.config.entities ?? [])].filter(Boolean);
  }

  receive(hass: HomeAssistant): void {
    if (this.hass !== hass) this.hass = hass;
  }

  protected onPress(_action: string, _target: HTMLElement): void {}

  protected onHold(_action: string, _target: HTMLElement): void {}

  setConfig(config: C): void {
    if (!config?.entity && !config?.entities?.length) throw new Error("entity is required");
    this.config = config;
    this.requestUpdate();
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

  protected close(): void {
    this.dispatchEvent(new CustomEvent("wallview-close", { bubbles: true, composed: true }));
  }

  protected header(extra: TemplateResult | typeof nothing = nothing, subtitle?: string): TemplateResult {
    const s = this.stateObj;
    const name = this.config.name ?? (s && this.hass ? entityName(this.hass, s, this.config.area) : this.config.entity);
    return html`<div class="bar"><button class="back" data-press="back" aria-label="back">${icon("back")}</button><div class="t2"><span class="title">${name}</span><div class="st">${subtitle ?? this.config.area ?? ""}</div></div>${extra}</div>`;
  }
}

export const percent = (value: number): number => Math.max(0, Math.min(100, Math.round(value)));
