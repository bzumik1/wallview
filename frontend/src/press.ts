export const PRESS_DELAY_MS = 60;
export const PRESS_HOLD_MS = 80;
export const LONG_PRESS_MS = 600;
export const SLOP_DP = 10;

type Listener = (event: PointerEvent) => void;

const listen = (node: EventTarget, on: boolean, events: Record<string, Listener>, capture = false): void => {
  for (const [type, handler] of Object.entries(events)) node[on ? "addEventListener" : "removeEventListener"](type, handler as EventListener, capture);
};

export const GESTURE_RESET = "wallview-gesture-reset";

export interface PressHandlers {
  tap(target: HTMLElement): void;
  longPress?(target: HTMLElement): void;
  pressed(target: HTMLElement, on: boolean): void;
}

export class PressController {
  private target?: HTMLElement;
  private pointerId = -1;
  private x = 0;
  private y = 0;
  private long = false;
  private pressTimer = 0;
  private longTimer = 0;

  constructor(private readonly host: HTMLElement, private readonly handlers: PressHandlers, private readonly selector = "[data-press]") {}

  private events(): Record<string, Listener> {
    return { pointerdown: this.down, pointermove: this.move, pointerup: this.up, pointercancel: this.cancel, contextmenu: this.contextMenu as Listener };
  }

  attach(): void {
    listen(this.host, true, this.events());
  }

  detach(): void {
    listen(this.host, false, this.events());
    this.reset();
  }

  private contextMenu = (event: Event): void => event.preventDefault();

  private down = (event: PointerEvent): void => {
    if (!event.isPrimary) return;
    const target = (event.composedPath().find((node) => node instanceof HTMLElement && node.matches(this.selector)) as HTMLElement | undefined) ?? undefined;
    if (!target || target.hasAttribute("disabled") || target.hasAttribute("data-hold")) return;
    this.reset();
    this.target = target;
    this.pointerId = event.pointerId;
    this.x = event.clientX;
    this.y = event.clientY;
    this.long = false;
    this.pressTimer = window.setTimeout(() => this.handlers.pressed(target, true), PRESS_DELAY_MS);
    if (this.handlers.longPress && target.hasAttribute("data-long")) {
      this.longTimer = window.setTimeout(() => {
        this.long = true;
        this.handlers.pressed(target, false);
        this.handlers.longPress?.(target);
      }, LONG_PRESS_MS);
    }
  };

  private move = (event: PointerEvent): void => {
    if (!this.target || event.pointerId !== this.pointerId) return;
    if (Math.hypot(event.clientX - this.x, event.clientY - this.y) > SLOP_DP) this.reset();
  };

  private up = (event: PointerEvent): void => {
    if (!this.target || event.pointerId !== this.pointerId) return;
    const target = this.target;
    const long = this.long;
    this.reset();
    if (long) return;
    this.handlers.pressed(target, true);
    window.setTimeout(() => this.handlers.pressed(target, false), PRESS_HOLD_MS);
    this.handlers.tap(target);
  };

  private cancel = (): void => this.reset();

  private reset(): void {
    window.clearTimeout(this.pressTimer);
    window.clearTimeout(this.longTimer);
    if (this.target) this.handlers.pressed(this.target, false);
    this.target = undefined;
    this.pointerId = -1;
  }
}

export interface HoldClaim {
  key: string;
  action: string;
  ms: number;
}

export interface HoldHandlers {
  claim(target: HTMLElement): HoldClaim | undefined;
  done(target: HTMLElement, claim: HoldClaim): void;
  released?(claim: HoldClaim): void;
}

export class HoldController {
  private target?: HTMLElement;
  private claimed?: HoldClaim;
  private pointerId = -1;
  private x = 0;
  private y = 0;
  private timer = 0;
  private rejected?: Event;

  constructor(private readonly host: HTMLElement, private readonly handlers: HoldHandlers, private readonly selector = "[data-hold]") {}

  attach(): void {
    listen(this.host, true, { pointerdown: this.down });
  }

  detach(): void {
    listen(this.host, false, { pointerdown: this.down });
    this.cancel();
  }

  cancel = (): void => {
    window.clearTimeout(this.timer);
    if (this.target) {
      this.gesture(false);
      this.target.removeAttribute("data-holding");
      try {
        this.target.releasePointerCapture?.(this.pointerId);
      } catch {}
    }
    this.target = undefined;
    this.claimed = undefined;
    this.pointerId = -1;
  };

  #rendered?: string;

  rendered(state?: { entity_id: string; state: string }): void {
    this.#rendered = state && state.entity_id + "|" + state.state;
    this.verify();
  }

  matches(state?: { entity_id: string; state: string }): boolean {
    return !!state && this.#rendered === state.entity_id + "|" + state.state;
  }

  verify(): void {
    if (this.target && !this.valid()) this.cancel();
  }

  private gesture(on: boolean): void {
    const document = this.host.ownerDocument;
    listen(document, on, { pointerdown: this.other, pointermove: this.move, pointerup: this.up, pointercancel: this.lost, lostpointercapture: this.lost }, true);
    listen(document, on, { visibilitychange: this.cancel });
    listen(window, on, { [GESTURE_RESET]: this.scoped });
  }

  private scoped = (event: Event): void => {
    const scope = (event as CustomEvent<Node | undefined>).detail;
    if (!scope || scope.contains(this.host)) this.cancel();
  };

  private visible(): boolean {
    for (let node = this.host; node; node = (node.getRootNode() as ShadowRoot).host as HTMLElement) {
      if (node.hasAttribute("data-display-off")) return false;
    }
    return this.host.checkVisibility?.() !== false;
  }

  private valid(): boolean {
    const { target, claimed } = this;
    if (!target || !claimed || !this.host.isConnected || !target.isConnected || !this.visible()) return false;
    if (target.hasAttribute("disabled") || !target.matches(this.selector)) return false;
    return this.handlers.claim(target)?.key === claimed.key;
  }

  private mine(event: PointerEvent): boolean {
    return !!this.target && event.pointerId === this.pointerId;
  }

  private outside(event: PointerEvent): boolean {
    const box = this.target!.getBoundingClientRect();
    return (box.width > 0 || box.height > 0) && (event.clientX < box.left || event.clientX > box.right || event.clientY < box.top || event.clientY > box.bottom);
  }

  private down = (event: PointerEvent): void => {
    if (event === this.rejected || this.target || !event.isPrimary || event.button > 0 || !this.visible()) return;
    const target = event.composedPath().find((node) => node instanceof HTMLElement && node.matches(this.selector)) as HTMLElement | undefined;
    if (!target || target.hasAttribute("disabled")) return;
    const claim = this.handlers.claim(target);
    if (!claim) return;
    this.target = target;
    this.claimed = claim;
    this.pointerId = event.pointerId;
    this.x = event.clientX;
    this.y = event.clientY;
    target.toggleAttribute("data-holding", true);
    try {
      target.setPointerCapture?.(event.pointerId);
    } catch {}
    this.gesture(true);
    this.timer = window.setTimeout(this.complete, claim.ms);
  };

  private other = (event: PointerEvent): void => {
    if (this.mine(event)) return;
    this.rejected = event;
    this.cancel();
  };

  private move = (event: PointerEvent): void => {
    if (this.mine(event) && (Math.hypot(event.clientX - this.x, event.clientY - this.y) > SLOP_DP || this.outside(event))) this.cancel();
  };

  private up = (event: PointerEvent): void => {
    if (!this.mine(event)) return;
    const claim = this.claimed!;
    this.cancel();
    this.handlers.released?.(claim);
  };

  private lost = (event: PointerEvent): void => {
    if (this.mine(event)) this.cancel();
  };

  private complete = (): void => {
    const { target, claimed } = this;
    const valid = this.valid();
    this.cancel();
    if (valid && target && claimed) this.handlers.done(target, claimed);
  };
}
