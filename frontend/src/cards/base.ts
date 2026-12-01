import { LitElement } from "lit";
import type { HomeAssistant } from "../hass";
import { PressController } from "../press";
import type { CardConfig } from "../strategy";

export const CONFIRM_TIMEOUT_MS = 5000;
export const FAILED_SHOWN_MS = 4000;

export interface Pending {
  entities: string[];
  expected: (hass: HomeAssistant) => boolean;
  timer: number;
}

export const fire = (node: HTMLElement, type: string, detail?: unknown): void => {
  node.dispatchEvent(new CustomEvent(type, { detail, bubbles: true, composed: true }));
};

export abstract class WallViewCard<C extends CardConfig = CardConfig> extends LitElement {
  config!: C;
  areaName?: string;
  active = false;
  protected pending?: Pending;
  protected failedUntil = 0;
  private failTimer = 0;
  private _hass?: HomeAssistant;
  private press = new PressController(this, {
    tap: (target) => this.onTap(target),
    longPress: (target) => this.onLongPress(target),
    pressed: (target, on) => target.classList.toggle("pressed", on),
  });

  get hass(): HomeAssistant | undefined {
    return this._hass;
  }

  set hass(hass: HomeAssistant | undefined) {
    this._hass = hass;
    if (hass && this.pending && this.pending.expected(hass)) this.settle();
    this.requestUpdate();
  }

  setConfig(config: C): void {
    this.validate(config);
    this.config = config;
    this.requestUpdate();
  }

  getCardSize(): number {
    return 2;
  }

  getGridOptions(): Record<string, number> {
    return { columns: 6, rows: 2, min_columns: 6, min_rows: 2 };
  }

  abstract entities(): readonly string[];

  setActive(active: boolean): void {
    this.active = active;
  }

  protected abstract validate(config: C): void;

  protected onTap(_target: HTMLElement): void {}

  protected onLongPress(_target: HTMLElement): void {
    this.openDetails();
  }

  protected openDetails(): void {
    fire(this, "wallview-details", { config: this.config, areaName: this.areaName });
  }

  connectedCallback(): void {
    super.connectedCallback();
    this.press.attach();
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.press.detach();
    window.clearTimeout(this.pending?.timer);
    window.clearTimeout(this.failTimer);
    this.pending = undefined;
  }

  protected get failed(): boolean {
    return Date.now() < this.failedUntil;
  }

  protected get disconnected(): boolean {
    return this._hass?.connected === false;
  }

  protected command(entities: string[], expected: (hass: HomeAssistant) => boolean, call: () => Promise<unknown>): void {
    if (!this._hass || this.disconnected) return;
    window.clearTimeout(this.pending?.timer);
    const timer = window.setTimeout(() => this.fail(), CONFIRM_TIMEOUT_MS);
    this.pending = { entities, expected, timer };
    fire(this, "wallview-pending", { delta: 1 });
    this.requestUpdate();
    call().catch(() => this.fail());
  }

  private settle(): void {
    if (!this.pending) return;
    window.clearTimeout(this.pending.timer);
    this.pending = undefined;
    fire(this, "wallview-pending", { delta: -1 });
  }

  private fail(): void {
    if (!this.pending) return;
    this.settle();
    this.failedUntil = Date.now() + FAILED_SHOWN_MS;
    window.clearTimeout(this.failTimer);
    this.failTimer = window.setTimeout(() => this.requestUpdate(), FAILED_SHOWN_MS);
    this.requestUpdate();
  }
}
