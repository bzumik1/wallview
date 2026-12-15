export const PRESS_DELAY_MS = 60;
export const PRESS_HOLD_MS = 80;
export const LONG_PRESS_MS = 600;
export const SLOP_DP = 10;
export const SCENE_HOLD_MS = 1000;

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
  #target?: HTMLElement;
  #pointerId = -1;
  #x = 0;
  #y = 0;
  #long = false;
  #pressTimer = 0;
  #longTimer = 0;
  #action?: string;
  #read?: () => string;
  #rendered?: string;

  bind(read: () => string): void {
    this.#read = read;
    const key = read();
    if (key !== this.#rendered) this.#reset();
    this.#rendered = key;
  }

  #valid(target: HTMLElement): boolean {
    return target.dataset.press === this.#action && target.isConnected && this.#read?.() === this.#rendered && !target.hasAttribute("disabled") && !target.hasAttribute("data-hold");
  }

  readonly #host: HTMLElement;
  readonly #handlers: PressHandlers;
  readonly #selector: string;

  constructor(host: HTMLElement, handlers: PressHandlers, selector = "[data-press]") {
    this.#host = host;
    this.#handlers = handlers;
    this.#selector = selector;
  }

  #events(): Record<string, Listener> {
    return { pointerdown: this.#down, pointermove: this.#move, pointerup: this.#up, pointercancel: this.#cancel, contextmenu: this.#contextMenu as Listener };
  }

  attach(): void {
    listen(this.#host, true, this.#events());
  }

  detach(): void {
    listen(this.#host, false, this.#events());
    this.#reset();
  }

  #contextMenu = (event: Event): void => event.preventDefault();

  #down = (event: PointerEvent): void => {
    if (!event.isPrimary) return;
    const target = (event.composedPath().find((node) => node instanceof HTMLElement && node.matches(this.#selector)) as HTMLElement | undefined) ?? undefined;
    if (!target) return;
    this.#reset();
    this.#action = target.dataset.press;
    if (!this.#valid(target)) return;
    this.#target = target;
    this.#pointerId = event.pointerId;
    this.#x = event.clientX;
    this.#y = event.clientY;
    this.#long = false;
    this.#pressTimer = window.setTimeout(() => this.#handlers.pressed(target, true), PRESS_DELAY_MS);
    if (this.#handlers.longPress && target.hasAttribute("data-long")) {
      this.#longTimer = window.setTimeout(() => {
        this.#long = true;
        this.#handlers.pressed(target, false);
        if (this.#valid(target) && target.hasAttribute("data-long")) this.#handlers.longPress?.(target);
      }, LONG_PRESS_MS);
    }
  };

  #move = (event: PointerEvent): void => {
    if (!this.#target || event.pointerId !== this.#pointerId) return;
    if (Math.hypot(event.clientX - this.#x, event.clientY - this.#y) > SLOP_DP) this.#reset();
  };

  #up = (event: PointerEvent): void => {
    if (!this.#target || event.pointerId !== this.#pointerId) return;
    const target = this.#target;
    const long = this.#long;
    const same = this.#valid(target);
    this.#reset();
    if (long || !same) return;
    this.#handlers.pressed(target, true);
    window.setTimeout(() => this.#handlers.pressed(target, false), PRESS_HOLD_MS);
    this.#handlers.tap(target);
  };

  #cancel = (): void => this.#reset();

  #reset(): void {
    window.clearTimeout(this.#pressTimer);
    window.clearTimeout(this.#longTimer);
    if (this.#target) this.#handlers.pressed(this.#target, false);
    this.#target = undefined;
    this.#pointerId = -1;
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
  #target?: HTMLElement;
  #claimed?: HoldClaim;
  #pointerId = -1;
  #x = 0;
  #y = 0;
  #timer = 0;
  #rejected?: Event;

  readonly #host: HTMLElement;
  readonly #handlers: HoldHandlers;
  readonly #selector: string;

  constructor(host: HTMLElement, handlers: HoldHandlers, selector = "[data-hold]") {
    this.#host = host;
    this.#handlers = handlers;
    this.#selector = selector;
  }

  attach(): void {
    listen(this.#host, true, { pointerdown: this.#down });
  }

  detach(): void {
    listen(this.#host, false, { pointerdown: this.#down });
    this.cancel();
  }

  cancel = (): void => {
    window.clearTimeout(this.#timer);
    if (this.#target) {
      this.#gesture(false);
      this.#target.removeAttribute("data-holding");
      try {
        this.#target.releasePointerCapture?.(this.#pointerId);
      } catch {}
    }
    this.#target = undefined;
    this.#claimed = undefined;
    this.#pointerId = -1;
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
    if (this.#target && !this.#valid()) this.cancel();
  }

  #gesture(on: boolean): void {
    const document = this.#host.ownerDocument;
    listen(document, on, { pointerdown: this.#other, pointermove: this.#move, pointerup: this.#up, pointercancel: this.#lost, lostpointercapture: this.#lost }, true);
    listen(document, on, { visibilitychange: this.cancel });
    listen(window, on, { [GESTURE_RESET]: this.#scoped });
  }

  #scoped = (event: Event): void => {
    const scope = (event as CustomEvent<Node | undefined>).detail;
    if (!scope || scope.contains(this.#host)) this.cancel();
  };

  #visible(): boolean {
    for (let node = this.#host; node; node = (node.getRootNode() as ShadowRoot).host as HTMLElement) {
      if (node.hasAttribute("data-display-off")) return false;
    }
    return this.#host.checkVisibility?.() !== false;
  }

  #valid(): boolean {
    const target = this.#target;
    const claimed = this.#claimed;
    if (!target || !claimed || !this.#host.isConnected || !target.isConnected || !this.#visible()) return false;
    if (target.hasAttribute("disabled") || !target.matches(this.#selector)) return false;
    return this.#handlers.claim(target)?.key === claimed.key;
  }

  #mine(event: PointerEvent): boolean {
    return !!this.#target && event.pointerId === this.#pointerId;
  }

  #outside(event: PointerEvent): boolean {
    const box = this.#target!.getBoundingClientRect();
    return (box.width > 0 || box.height > 0) && (event.clientX < box.left || event.clientX > box.right || event.clientY < box.top || event.clientY > box.bottom);
  }

  #down = (event: PointerEvent): void => {
    if (event === this.#rejected || this.#target || !event.isPrimary || event.button > 0 || !this.#visible()) return;
    const target = event.composedPath().find((node) => node instanceof HTMLElement && node.matches(this.#selector)) as HTMLElement | undefined;
    if (!target || target.hasAttribute("disabled")) return;
    const claim = this.#handlers.claim(target);
    if (!claim) return;
    this.#target = target;
    this.#claimed = claim;
    this.#pointerId = event.pointerId;
    this.#x = event.clientX;
    this.#y = event.clientY;
    target.toggleAttribute("data-holding", true);
    try {
      target.setPointerCapture?.(event.pointerId);
    } catch {}
    this.#gesture(true);
    this.#timer = window.setTimeout(this.#complete, claim.ms);
  };

  #other = (event: PointerEvent): void => {
    if (this.#mine(event)) return;
    this.#rejected = event;
    this.cancel();
  };

  #move = (event: PointerEvent): void => {
    if (this.#mine(event) && (Math.hypot(event.clientX - this.#x, event.clientY - this.#y) > SLOP_DP || this.#outside(event))) this.cancel();
  };

  #up = (event: PointerEvent): void => {
    if (!this.#mine(event)) return;
    const claim = this.#claimed!;
    this.cancel();
    this.#handlers.released?.(claim);
  };

  #lost = (event: PointerEvent): void => {
    if (this.#mine(event)) this.cancel();
  };

  #complete = (): void => {
    const target = this.#target;
    const claimed = this.#claimed;
    const valid = this.#valid();
    this.cancel();
    if (valid && target && claimed) this.#handlers.done(target, claimed);
  };
}
