import { LitElement } from "lit";
import type { HomeAssistant } from "../hass";
import { PressController } from "../press";
import type { CardConfig } from "../strategy";

export const CONFIRM_TIMEOUT_MS = 5000;
export const FAILED_SHOWN_MS = 4000;
export const STOP_ARM_MS = 600;

export interface Pending<S = string> {
  shown?: S;
  expected: (hass: HomeAssistant) => boolean;
  timer: number;
}

export const fire = (node: HTMLElement, type: string, detail?: unknown): void => {
  node.dispatchEvent(new CustomEvent(type, { detail, bubbles: true, composed: true }));
};

export abstract class WallViewCard<C extends CardConfig = CardConfig, S = string> extends LitElement {
  config!: C;
  areaName?: string;
  active = false;
  managed = false;
  compact = false;
  paused = false;
  latest?: HomeAssistant;
  protected pending?: Pending<S>;
  protected failedUntil = 0;
  private failedExpected?: (hass: HomeAssistant) => boolean;
  private failTimer = 0;
  private _hass?: HomeAssistant;
  private isOffline = false;
  private press = new PressController(this, {
    tap: (target) => this.onTap(target),
    longPress: (target) => this.onLongPress(target),
    pressed: (target, on) => target.toggleAttribute("data-pressed", on),
  });

  get offline(): boolean {
    return this.isOffline;
  }

  set offline(offline: boolean) {
    if (offline === this.isOffline) return;
    this.isOffline = offline;
    this.toggleAttribute("offline", offline);
    this.requestUpdate();
  }

  get hass(): HomeAssistant | undefined {
    return this._hass;
  }

  set hass(hass: HomeAssistant | undefined) {
    this._hass = hass;
    if (hass && this.pending?.expected(hass)) this.settle();
    if (hass && this.failedExpected?.(hass)) {
      this.failedExpected = undefined;
      this.failedUntil = 0;
    }
    this.requestUpdate();
  }

  receive(hass: HomeAssistant): void {
    if (this._hass !== hass) this.hass = hass;
  }

  confirm(hass: HomeAssistant): void {
    if (this.pending?.expected(hass)) this.hass = hass;
  }

  refresh(): void {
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
    const event = new CustomEvent("wallview-details", { detail: { config: this.config, areaName: this.areaName }, bubbles: true, composed: true, cancelable: true });
    this.dispatchEvent(event);
    const entity = (this.config as CardConfig & { entity?: string }).entity;
    if (!event.defaultPrevented && entity) fire(this, "hass-more-info", { entityId: entity });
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

  protected get showsOffline(): boolean {
    return this.managed ? this.offline : this.disconnected;
  }

  protected command(expected: (hass: HomeAssistant) => boolean, call: () => Promise<unknown>, shown?: S): boolean {
    if (!this._hass || this.disconnected) return false;
    window.clearTimeout(this.pending?.timer);
    const pending: Pending<S> = { expected, timer: window.setTimeout(() => this.fail(pending), CONFIRM_TIMEOUT_MS), shown };
    this.pending = pending;
    this.failedUntil = 0;
    fire(this, "wallview-pending", { card: this, on: true });
    this.requestUpdate();
    call().catch(() => this.fail(pending));
    return true;
  }

  private settle(): void {
    if (!this.pending) return;
    window.clearTimeout(this.pending.timer);
    this.pending = undefined;
    fire(this, "wallview-pending", { card: this, on: false });
    this.settled();
  }

  protected settled(): void {}

  private stopSeen = new Map<string, number>();

  protected stopArmed(key: string, moving: boolean): boolean {
    if (!moving) {
      this.stopSeen.delete(key);
      return true;
    }
    const seen = this.stopSeen.get(key);
    if (seen === undefined) {
      this.stopSeen.set(key, Date.now());
      window.setTimeout(() => this.requestUpdate(), STOP_ARM_MS);
      return false;
    }
    return Date.now() - seen >= STOP_ARM_MS;
  }

  private fail(pending: Pending<S>): void {
    if (this.pending !== pending) return;
    this.failedExpected = pending.expected;
    this.failedUntil = Date.now() + FAILED_SHOWN_MS;
    this.settle();
    window.clearTimeout(this.failTimer);
    this.failTimer = window.setTimeout(() => this.requestUpdate(), FAILED_SHOWN_MS);
    this.requestUpdate();
  }
}
