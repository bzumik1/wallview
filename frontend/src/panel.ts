import { html, render } from "lit";
import type { WallViewCard } from "./cards/base";
import { hasDetails } from "./cards/tile";
import { loadDetails } from "./lazy";
import { GESTURE_RESET } from "./press";
import { formatTime, numberFormat, useHomeTimeZone } from "./fmt";
import { domainOf, type HomeAssistant, type PanelInfo } from "./hass";
import { t } from "./i18n";
import { icon } from "./icons";
import { panelStyles } from "./panel-styles";
import { atRest, guardKey, READY_HASH, reloadReason, withoutReadyHash } from "./rest";
import { generateDashboard, type CardConfig, type DashboardConfig, type PanelSettings, type ViewConfig } from "./strategy";
import { registriesChanged, UpdateIndex, type Watcher } from "./updates";
import { isTall } from "./tokens";
import { reloadOnce, VERSION } from "./version";
import { dependencies, visible, type Dependencies } from "./visibility";

const STRATEGY = "custom:wallview";
const VIEW = "custom:wallview-view";
const HOME = "custom:wallview-home";
const FONT = '16px "WallView Inter"';
const FONT_WAIT_MS = 3000;
const REGENERATE_MS = 2000;
const RETRY_MS = 5000;
const RETURN_AFTER_UNMOUNT_MS = 30_000;
const OFFLINE_DELAY_MS = 2000;
const AGGREGATE_MS = 500;
const DEFAULT_SETTINGS: PanelSettings = { rest_page: "home", return_home_after: 120, hold_scenes: [] };

let firstVersion: string | undefined;
let firstBuild: string | undefined;

type Overlay = HTMLElement &
  Watcher & { setConfig(config: unknown): void; setActive(active: boolean): void; hass?: HomeAssistant; overlay: boolean; offline: boolean; aggregate: boolean };

interface OpenOverlay {
  kind: string;
  wrap: HTMLElement;
  element: Overlay;
}

const DETAIL_KINDS: Record<string, string> = { light: "dimmer", cover: "cover", climate: "climate", media_player: "media", lock: "lock" };
const DETAIL_CARDS = new Set(Object.values(DETAIL_KINDS).map((kind) => `wallview-${kind}`));
const OVERLAY_SAMPLES: [string, string | undefined][] = [
  ["dimmer", "light"],
  ["list", "light"],
  ["rooms", undefined],
  ["cover", "cover"],
  ["climate", "climate"],
  ["media", "media_player"],
  ["lock", "lock"],
];
const isCard = (element: unknown): element is WallViewCard =>
  !!element &&
  typeof (element as WallViewCard).entities === "function" && typeof (element as WallViewCard).receive === "function" && typeof (element as WallViewCard).setActive === "function";

interface Slot {
  slot: HTMLElement;
  card: WallViewCard;
  visibility?: unknown;
  deps?: Dependencies;
}

interface Page {
  view: ViewConfig;
  element: HTMLElement;
  cards: WallViewCard[];
  slots: Slot[];
  bar?: Watcher & { render(): void };
  home: boolean;
}

type LovelaceConfig = { strategy?: Record<string, unknown>; views?: (ViewConfig & { subview?: boolean; strategy?: unknown; visible?: unknown })[]; wallview?: Partial<PanelSettings> };

const tagOf = (type: string): string | undefined => (type.startsWith("custom:wallview-") ? type.slice(7) : undefined);

const idle = (callback: () => void): void => {
  const request = (window as unknown as { requestIdleCallback?: (cb: () => void, options?: { timeout: number }) => number }).requestIdleCallback;
  if (request) request(callback, { timeout: 2000 });
  else window.setTimeout(callback, 50);
};

const normalizeStrategy = (strategy: Record<string, unknown>): Record<string, unknown> => {
  const keys = Object.keys(strategy);
  if (keys.length === 2 && "type" in strategy && "options" in strategy && strategy.options && typeof strategy.options === "object") {
    return { type: strategy.type, ...(strategy.options as Record<string, unknown>) };
  }
  return strategy;
};

export class WallViewPanel extends HTMLElement {
  static readonly version = VERSION;
  private _hass?: HomeAssistant;
  private _panel?: PanelInfo;
  private root: ShadowRoot;
  private pager: HTMLElement;
  private dots: HTMLElement;
  private overlays: HTMLElement;
  private stack: OpenOverlay[] = [];
  private overlayCache = new Map<string, OpenOverlay>();
  private overlayIndex = new UpdateIndex<Watcher>();
  private pages: Page[] = [];
  private index = new UpdateIndex<Watcher>();
  private kept = new Set<number>();
  private pendingCards = new Set<WallViewCard>();
  private latestCards = new Set<WallViewCard>();
  private current = 0;
  private pendingPage = 0;
  private swiping = false;
  private deferredFrom?: HomeAssistant;
  private observer?: IntersectionObserver;
  private settings: PanelSettings = DEFAULT_SETTINGS;
  private source?: LovelaceConfig;
  private generatedJson = "";
  private loading = false;
  private loadAgain = false;
  private subscribedPath?: string;
  private unsubscribe?: () => void;
  private timers = { regenerate: 0, rest: 0, wanted: 0, offline: 0, minute: 0, unmount: 0, retry: 0, cancel: 0, swipe: 0, aggregate: 0 };
  private displayOff = false;
  private display?: Watcher;
  private displaySearched?: unknown;
  private tickSkipped = false;
  private lastTouch = Date.now();
  private pointerDown = false;
  private waitingSince = 0;
  private wanted?: "rebuild" | "reload";
  private ready = false;
  private savedUrl = "";
  private themed = false;
  private offline = false;
  private generation = 0;
  private unmountTouch?: () => void;

  constructor() {
    super();
    this.root = this.attachShadow({ mode: "open" });
    render(
      html`<style>${panelStyles}</style>
        <div class="wv-bg bg"></div>
        <div class="pager" id="pager"></div>
        <div class="dots" id="dots"></div>
        <div class="overlays" id="overlays"></div>`,
      this.root,
    );
    this.pager = this.root.getElementById("pager")!;
    this.dots = this.root.getElementById("dots")!;
    this.overlays = this.root.getElementById("overlays")!;
    this.addEventListener("wallview-details", (e) => this.onDetails(e as CustomEvent));
    this.addEventListener("wallview-index", () => this.openRooms());
    this.addEventListener("wallview-jump", (e) => {
      this.closeOverlays();
      this.jump((e as CustomEvent<{ page: number }>).detail.page);
    });
    this.addEventListener("wallview-close", (e) => {
      e.stopPropagation();
      this.closeTop();
    });
    this.addEventListener("wallview-close-overlays", () => this.closeOverlays());
    this.addEventListener("contextmenu", (e) => e.preventDefault());
    this.addEventListener("wallview-pending", (e) => {
      const detail = (e as CustomEvent<{ card: WallViewCard; on: boolean }>).detail;
      if (detail.on) this.pendingCards.add(detail.card);
      else this.pendingCards.delete(detail.card);
    });
    this.pager.addEventListener("click", (e) => {
      const target = e.target as HTMLElement;
      if (target.classList.contains("zone") || target.closest("[data-index-open]")) this.dispatchEvent(new CustomEvent("wallview-index", { bubbles: true, composed: true }));
    });
    this.pager.addEventListener("pointercancel", () => {
      this.startSwipe();
      const left = this.pager.scrollLeft;
      window.clearTimeout(this.timers.cancel);
      this.timers.cancel = window.setTimeout(() => {
        if (this.pager.scrollLeft === left) this.settle();
      }, 200);
    });
    if ("onscrollend" in window) this.pager.addEventListener("scrollend", () => this.settle());
    else {
      let timer = 0;
      this.pager.addEventListener(
        "scroll",
        () => {
          if (!this.swiping) this.startSwipe();
          window.clearTimeout(timer);
          timer = window.setTimeout(() => this.settle(), 120);
        },
        { passive: true },
      );
    }
  }

  private startSwipe(): void {
    this.swiping = true;
    for (const card of this.latestCards) card.paused = true;
    window.clearTimeout(this.timers.swipe);
    this.timers.swipe = window.setTimeout(() => this.settle(), 2000);
  }

  get hass(): HomeAssistant | undefined {
    return this._hass;
  }

  set hass(hass: HomeAssistant) {
    const previous = this._hass;
    this._hass = hass;
    if (!this.isConnected) return;
    if (!previous) {
      this.start();
      return;
    }
    if (hass.connected !== previous.connected) this.connection(hass.connected);
    if (!this.pages.length) return;
    if (this.display?.entities().some((id) => previous.states[id] !== hass.states[id])) this.display.receive(hass);
    if (this.source?.strategy && registriesChanged(previous, hass)) this.scheduleRegenerate();
    for (const card of this.pendingCards) card.confirm(hass);
    for (const card of this.latestCards) card.latest = hass;
    if (this.stack.length) {
      for (const watcher of this.overlayIndex.changed(previous, hass)) watcher.receive(hass);
      if (this.stack.some((entry) => entry.element.aggregate)) this.scheduleAggregate();
      this.deferredFrom ??= previous;
      return;
    }
    if (this.swiping) {
      this.deferredFrom ??= previous;
      return;
    }
    this.handOut(this.deferredFrom ?? previous, hass);
    this.deferredFrom = undefined;
  }

  set panel(panel: PanelInfo) {
    this._panel = panel;
    const version = String(panel?.config?.version ?? "");
    if (!version) return;
    firstVersion ??= version;
    const build = String(panel?.config?.build ?? "");
    if (build) firstBuild ??= build;
    if (build && firstBuild !== build) {
      this.want("reload");
      return;
    }
    let guard: string | null = null;
    try {
      guard = sessionStorage.getItem("wallview-reload");
    } catch {
      guard = null;
    }
    const reason = reloadReason({ builtIn: VERSION, atLoad: firstVersion, current: version, guard });
    if (!reason) return;
    if (reason === "stale-bundle") {
      try {
        sessionStorage.setItem("wallview-reload", guardKey(VERSION, firstVersion));
      } catch {
        return;
      }
    }
    this.want("reload");
  }

  set route(_route: unknown) {}

  set narrow(_narrow: boolean) {}

  connectedCallback(): void {
    useHomeTimeZone(true);
    window.clearTimeout(this.timers.unmount);
    this.unmountTouch?.();
    this.unmountTouch = undefined;
    this.savedUrl = withoutReadyHash(location.pathname + location.search);
    window.addEventListener("pointerdown", this.windowDown, { capture: true, passive: true });
    window.addEventListener("pointerup", this.windowUp, { capture: true, passive: true });
    window.addEventListener("pointercancel", this.windowUp, { capture: true, passive: true });
    document.addEventListener("visibilitychange", this.visibility);
    document.fonts?.load(FONT).catch(() => undefined);
    this.minuteTick();
    for (const page of this.pages) this.observer?.observe(page.element);
    if (!this._hass) return;
    if (!this.pages.length) {
      this.start();
      if (this.wanted) this.tryWanted();
      return;
    }
    this.display?.receive(this._hass);
    this.connection(this._hass.connected);
    const urlPath = this.dashboardPath();
    if (urlPath && !this.unsubscribe) this.subscribe(urlPath).catch(() => undefined);
    const index = this.current;
    this.kept.clear();
    this.activate(index);
    this.touched();
    if (this.wanted) this.tryWanted();
  }

  disconnectedCallback(): void {
    useHomeTimeZone(false);
    window.removeEventListener("pointerdown", this.windowDown, { capture: true });
    window.removeEventListener("pointerup", this.windowUp, { capture: true });
    window.removeEventListener("pointercancel", this.windowUp, { capture: true });
    document.removeEventListener("visibilitychange", this.visibility);
    this.observer?.disconnect();
    this.unsubscribe?.();
    this.unsubscribe = undefined;
    this.subscribedPath = undefined;
    for (const key of Object.keys(this.timers) as (keyof typeof this.timers)[]) if (key !== "unmount") window.clearTimeout(this.timers[key]);
    this.index.clear();
    this.kept.clear();
    this.pendingCards.clear();
    this.pointerDown = false;
    this.swiping = false;
    for (const page of this.pages) for (const card of page.cards) card.setActive(false);
    if (!this.settings.panel || location.pathname.startsWith("/wallview")) return;
    let last = Date.now();
    const touch = () => (last = Date.now());
    window.addEventListener("pointerdown", touch, { passive: true, capture: true });
    this.unmountTouch = () => window.removeEventListener("pointerdown", touch, { capture: true });
    const check = () => {
      if (this.isConnected || location.pathname.startsWith("/wallview")) return this.unmountTouch?.();
      const wait = RETURN_AFTER_UNMOUNT_MS - (Date.now() - last);
      if (wait > 0) {
        this.timers.unmount = window.setTimeout(check, wait);
        return;
      }
      this.unmountTouch?.();
      history.pushState(null, "", this.savedUrl);
      window.dispatchEvent(new CustomEvent("location-changed", { detail: { replace: false } }));
    };
    this.timers.unmount = window.setTimeout(check, RETURN_AFTER_UNMOUNT_MS);
  }

  private visibility = (): void => {
    if (!document.hidden && !this.swiping) {
      this.resume();
      for (const i of [this.current, this.restIndex()]) this.pages[i]?.bar?.render();
    }
  };

  private windowDown = (): void => {
    this.pointerDown = true;
    this.touched();
    if (this._hass && !this._hass.connected) this.showOffline();
  };

  private windowUp = (): void => {
    this.pointerDown = false;
    this.touched();
    if (this.wanted) this.tryWanted();
  };

  private start(): void {
    this.connection(this._hass!.connected);
    this.theme();
    this.load();
    this.touched();
  }

  private handOut(from: HomeAssistant | undefined, hass: HomeAssistant): void {
    for (const watcher of this.index.changed(from, hass)) watcher.receive(hass);
    this.updateVisibility(from, false);
  }

  private touched(): void {
    this.lastTouch = Date.now();
    window.clearTimeout(this.timers.rest);
    const after = this.settings.return_home_after;
    if (after > 0 && this.isConnected) this.timers.rest = window.setTimeout(() => this.returnToRest(), after * 1000);
  }

  private restIndex(): number {
    if (this.settings.rest_page !== "panel") return 0;
    return Math.max(0, this.pages.findIndex((p) => p.view.area === this.settings.panel_area));
  }

  private async closeDialogs(): Promise<void> {
    for (let i = 0; i < 3 && history.state?.dialog; i++) {
      await new Promise<void>((resolve) => {
        const timer = window.setTimeout(resolve, 500);
        window.addEventListener("popstate", () => (window.clearTimeout(timer), resolve()), { once: true });
        history.back();
      });
    }
  }

  private async returnToRest(): Promise<void> {
    if (this.pointerDown || this.pendingCards.size) {
      this.timers.rest = window.setTimeout(() => this.returnToRest(), RETRY_MS);
      return;
    }
    await this.closeDialogs();
    this.dispatchEvent(new CustomEvent("wallview-close-overlays", { bubbles: true, composed: true }));
    const rest = this.restIndex();
    if (rest !== this.current) this.jump(rest);
  }

  jump(page: number): void {
    this.activate(page);
    requestAnimationFrame(() => this.pager.scrollTo({ left: page * this.pager.clientWidth, behavior: "instant" as ScrollBehavior }));
  }

  private connection(connected: boolean): void {
    window.clearTimeout(this.timers.offline);
    if (connected) {
      if (this.offline) {
        this.offline = false;
        this.removeAttribute("offline");
        for (const entry of this.overlayCache.values()) entry.element.offline = false;
        for (const page of this.pages) for (const card of page.cards) card.offline = false;
        for (const card of this.latestCards) {
          card.offline = false;
          card.refresh();
        }
      }
      return;
    }
    this.timers.offline = window.setTimeout(() => this.showOffline(), OFFLINE_DELAY_MS);
  }

  private showOffline(): void {
    if (this.offline || this._hass?.connected !== false) return;
    window.clearTimeout(this.timers.offline);
    this.offline = true;
    this.setAttribute("offline", "");
    for (const entry of this.overlayCache.values()) entry.element.offline = true;
    for (const page of this.pages) for (const card of page.cards) card.offline = true;
    for (const card of this.latestCards) {
      card.offline = true;
      card.refresh();
    }
  }

  private theme(): void {
    if (this.themed || !this._hass) return;
    this.themed = true;
    const selected = (this._hass as unknown as { selectedTheme?: { theme?: string; dark?: boolean } }).selectedTheme;
    if (selected?.theme === "default" && selected.dark === true) return;
    this.dispatchEvent(new CustomEvent("settheme", { detail: { theme: "default", dark: true }, bubbles: true, composed: true }));
  }

  private dashboardPath(): string | undefined {
    const parts = location.pathname.split("/").filter(Boolean);
    return parts[0] === "wallview" && parts[1] ? parts[1] : (this._panel?.config?.dashboard as string | undefined);
  }

  private async subscribe(urlPath: string): Promise<void> {
    if (this.subscribedPath === urlPath) return;
    this.subscribedPath = urlPath;
    let unsubscribe: () => void;
    try {
      unsubscribe = await this._hass!.connection.subscribeEvents((event) => {
        if ((event as { data?: { url_path?: string } }).data?.url_path === urlPath) this.reloadConfig();
      }, "lovelace_updated");
    } catch (error) {
      if (this.subscribedPath === urlPath) this.subscribedPath = undefined;
      throw error;
    }
    if (!this.isConnected || this.subscribedPath !== urlPath) unsubscribe();
    else this.unsubscribe = unsubscribe;
  }

  private async load(): Promise<void> {
    if (!this._hass || !this.isConnected) return;
    if (this.loading) {
      this.loadAgain = true;
      return;
    }
    this.loading = true;
    try {
      const hass = this._hass;
      const urlPath = this.dashboardPath();
      let config: LovelaceConfig = { strategy: { type: STRATEGY } };
      if (urlPath) {
        await this.subscribe(urlPath).catch(() => undefined);
        try {
          config = await hass.connection.sendMessagePromise<LovelaceConfig>({ type: "lovelace/config", url_path: urlPath, force: false });
        } catch (error) {
          if ((error as { code?: string })?.code !== "config_not_found") {
            this.message(t(hass.locale?.language, "load_failed"));
            window.clearTimeout(this.timers.retry);
            this.timers.retry = window.setTimeout(() => this.load(), RETRY_MS);
            return;
          }
        }
      }
      if (!this.isConnected) return;
      this.source = config.strategy ? { ...config, strategy: normalizeStrategy(config.strategy) } : config;
      this.build(this.generate());
    } finally {
      this.loading = false;
      if (this.loadAgain) {
        this.loadAgain = false;
        this.load();
      }
    }
  }

  private reloadConfig(): void {
    this.source = undefined;
    this.want("rebuild");
  }

  private generate(): DashboardConfig | { message: string } {
    try {
      const hass = this._hass!;
      const config = this.source ?? { strategy: { type: STRATEGY } };
      const panel = new URLSearchParams(location.search).get("panel") ?? undefined;
      if (config.strategy) {
        if (config.strategy.type !== STRATEGY) return { message: `Strategy ${String(config.strategy.type)} is not supported on the panel` };
        return generateDashboard({ ...config.strategy, ...(panel ? { panel } : {}) }, hass);
      }
      const views = (config.views ?? []).filter((view) => (view.type === VIEW || Array.isArray(view.cards)) && !view.subview && !view.strategy).map((view) => ({ ...view, cards: view.cards ?? [] }));
      return { title: "WallView", views, wallview: { ...DEFAULT_SETTINGS, ...(config.wallview ?? {}), ...(panel ? { panel } : {}) } };
    } catch (error) {
      return { message: String((error as Error)?.message ?? error) };
    }
  }

  private scheduleRegenerate(): void {
    window.clearTimeout(this.timers.regenerate);
    this.timers.regenerate = window.setTimeout(() => {
      const run = () => {
        if (!this.isConnected) return;
        if (this.pointerDown) {
          this.timers.regenerate = window.setTimeout(run, RETRY_MS);
          return;
        }
        const next = this.generate();
        if (JSON.stringify(next) !== this.generatedJson) this.want("rebuild");
      };
      idle(run);
    }, REGENERATE_MS);
  }

  private want(what: "rebuild" | "reload"): void {
    if (this.wanted !== "reload") this.wanted = what;
    if (!this.waitingSince) this.waitingSince = Date.now();
    this.tryWanted();
  }

  private tryWanted(): void {
    window.clearTimeout(this.timers.wanted);
    if (!this.wanted || !this.isConnected) return;
    const rest = atRest({
      now: Date.now(),
      lastTouch: this.lastTouch,
      pointerDown: this.pointerDown,
      overlayOpen: this.stack.length > 0 || !!history.state?.dialog,
      intercomOpen: false,
      pendingCommands: this.pendingCards.size,
      displayOff: this.displayOff,
      waitingSince: this.waitingSince,
    });
    if (!rest) {
      this.timers.wanted = window.setTimeout(() => this.tryWanted(), RETRY_MS);
      return;
    }
    const what = this.wanted;
    this.wanted = undefined;
    this.waitingSince = 0;
    if (what === "reload") {
      this.closeDialogs().then(() => {
        history.replaceState(history.state, "", withoutReadyHash(location.pathname + location.search + location.hash));
        location.reload();
      });
      return;
    }
    if (!this.source) return void this.load();
    this.build(this.generate());
  }

  private message(text: string): void {
    this.index.clear();
    this.kept.clear();
    this.pages = [];
    this.pager.replaceChildren();
    const page = document.createElement("section");
    page.className = "page message";
    page.textContent = text;
    this.pager.append(page);
    this.signalReady();
  }

  private build(result: DashboardConfig | { message: string }): void {
    if ("message" in result) return this.message(result.message);
    try {
      this.buildPages(result);
    } catch (error) {
      this.message(String((error as Error)?.message ?? error));
    }
  }

  private buildPages(result: DashboardConfig): void {
    const hass = this._hass!;
    const area = this.pages[this.current]?.view.area;
    this.observer?.disconnect();
    this.index.clear();
    this.kept.clear();
    this.pendingCards.clear();
    this.latestCards.clear();
    this.closeOverlays();
    for (const page of this.pages) for (const card of page.cards) card.setActive(false);
    this.pages = [];
    this.pager.replaceChildren();
    this.generation++;
    this.display = undefined;
    this.displaySearched = undefined;
    this.generatedJson = JSON.stringify(result);
    this.settings = { ...DEFAULT_SETTINGS, ...result.wallview };
    const views = result.views.filter((view) => this.viewVisible(hass, view));
    this.observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) if (entry.isIntersecting && entry.intersectionRatio >= 0.5) this.pendingPage = Number((entry.target as HTMLElement).dataset.index);
      },
      { root: this.pager, threshold: [0.5] },
    );
    views.forEach((view, i) => {
      const page = this.createPage(view, i);
      this.pages.push(page);
      this.pager.append(page.element);
      this.observer!.observe(page.element);
    });
    const restore = area ? this.pages.findIndex((p) => p.view.area === area) : this.restIndex();
    this.current = -1;
    this.jump(Math.max(0, restore));
    this.touched();
    this.prerender(this.generation);
    this.signalReady();
  }

  private prerender(generation: number): void {
    const queue = this.pages.map((_, i) => i);
    const next = () => {
      if (generation !== this.generation || !this.isConnected) return;
      if (this.pointerDown || this.swiping) return void window.setTimeout(() => idle(next), 500);
      const i = queue.shift();
      if (i === undefined) return void idle(() => loadDetails().then(() => this.precreate(generation), () => undefined));
      if (!this.kept.has(i)) for (const card of this.pages[i].cards) if (!card.hass) card.receive(this._hass!);
      idle(next);
    };
    requestAnimationFrame(() => idle(next));
  }

  private precreate(generation: number): void {
    const queue = OVERLAY_SAMPLES.filter(([kind]) => !this.overlayCache.has(kind));
    const next = () => {
      if (generation !== this.generation || !this.isConnected || !this._hass) return;
      if (this.pointerDown || this.swiping) return void window.setTimeout(() => idle(next), 500);
      const item = queue.shift();
      if (!item) return;
      const [kind, domain] = item;
      if (!this.overlayCache.has(kind)) {
        const entry = this.ensureOverlay(kind);
        const hass = this._hass;
        const sample = domain ? Object.keys(hass.states).find((id) => domainOf(id) === domain) : undefined;
        if (kind === "rooms") entry.element.setConfig({ entity: "", rooms: [], current: 0 });
        else if (sample) entry.element.setConfig(kind === "list" ? { entity: sample, entities: [sample] } : { entity: sample });
        if (kind === "rooms" || sample) {
          entry.element.hass = hass;
          return void this.warm(entry, () => idle(next));
        }
      }
      idle(next);
    };
    idle(next);
  }

  private warm(entry: OpenOverlay, done: () => void): void {
    const ready = (entry.element as Overlay & { updateComplete?: Promise<unknown> }).updateComplete ?? Promise.resolve();
    ready.then(() => {
      const style = entry.wrap.style;
      if (entry.wrap.classList.contains("open") || !this.isConnected) return done();
      style.display = "block";
      style.visibility = "hidden";
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          style.display = "";
          style.visibility = "";
          done();
        }),
      );
    });
  }

  private ensureOverlay(kind: string): OpenOverlay {
    let entry = this.overlayCache.get(kind);
    if (entry) return entry;
    const wrap = document.createElement("div");
    wrap.className = "ov";
    const element = document.createElement(`wallview-${kind}-impl`) as Overlay;
    element.overlay = true;
    element.offline = this.offline;
    wrap.append(element);
    this.overlays.append(wrap);
    entry = { kind, wrap, element };
    this.overlayCache.set(kind, entry);
    return entry;
  }

  private onDetails(event: CustomEvent<{ config: { type?: string; entity?: string; entities?: string[]; kind?: string; name?: string }; areaName?: string }>): void {
    const { config, areaName } = event.detail;
    const hass = this._hass;
    if (!hass) return;
    if (config.type === "custom:wallview-group" && config.entities) {
      event.preventDefault();
      this.openOverlay("list", { entity: config.entities[0], entities: config.entities, kind: config.kind, name: config.name, area: areaName });
      return;
    }
    const entity = config.entity;
    const stateObj = entity ? hass.states[entity] : undefined;
    if (!entity || !stateObj) return;
    const domain = domainOf(entity);
    const kind = DETAIL_KINDS[domain];
    if (!kind || (domain === "light" && !hasDetails(stateObj)) || (domain === "lock" && stateObj.attributes.code_format)) return;
    event.preventDefault();
    this.openOverlay(kind, { entity, name: undefined, area: areaName });
  }

  private openRooms(): void {
    const rooms: { page: number; name: string; area?: string }[] = [];
    const seen = new Set<string>();
    this.pages.forEach((page, i) => {
      if (page.home) rooms.push({ page: i, name: t(this._hass?.locale?.language, "home") });
      else if (page.view.area && !seen.has(page.view.area)) {
        seen.add(page.view.area);
        rooms.push({ page: i, name: page.view.title, area: page.view.area });
      }
    });
    const current = this.pages[this.current]?.view.area;
    const currentPage = rooms.find((r) => (current ? r.area === current : r.page === this.current))?.page ?? this.current;
    this.openOverlay("rooms", { entity: "", rooms, current: currentPage });
  }

  private async openOverlay(kind: string, config: Record<string, unknown>): Promise<void> {
    try {
      await loadDetails();
    } catch {
      if (reloadOnce(`details:${VERSION}`)) return;
      const entity = typeof config.entity === "string" ? config.entity : "";
      if (entity && kind !== "list") this.dispatchEvent(new CustomEvent("hass-more-info", { bubbles: true, composed: true, detail: { entityId: entity } }));
      return;
    }
    const hass = this._hass;
    if (!hass || !this.isConnected) return;
    const entry = this.ensureOverlay(kind);
    const first = !this.stack.length;
    const open = this.stack.indexOf(entry);
    if (open >= 0) this.stack.splice(open, 1);
    this.stack.at(-1)?.element.setActive(false);
    entry.element.setConfig(config);
    entry.element.hass = hass;
    this.overlayIndex.watch(entry.element);
    this.stack.push(entry);
    this.stack.forEach((e, i) => (e.wrap.style.zIndex = String(i + 1)));
    entry.wrap.style.display = "";
    entry.wrap.style.visibility = "";
    entry.wrap.classList.add("open");
    window.dispatchEvent(new Event(GESTURE_RESET));
    entry.element.setActive(!this.displayOff);
    if (first) for (const card of this.latestCards) card.paused = true;
    this.touched();
  }

  private closeTop(): void {
    const entry = this.stack.pop();
    if (!entry) return;
    entry.wrap.classList.remove("open");
    entry.wrap.style.zIndex = "";
    entry.element.setActive(false);
    this.overlayIndex.unwatch(entry.element);
    if (this.stack.length) this.stack.at(-1)!.element.setActive(!this.displayOff);
    else this.overlaysClosed();
  }

  private closeOverlays(): void {
    if (!this.stack.length) return;
    while (this.stack.length) this.closeTop();
  }

  private overlaysClosed(): void {
    window.clearTimeout(this.timers.aggregate);
    this.timers.aggregate = 0;
    if (this.swiping) return;
    this.resume();
    if (this.tickSkipped && !this.displayOff) {
      this.tickSkipped = false;
      for (const i of [this.current, this.restIndex()]) this.pages[i]?.bar?.render();
      if (this._hass) this.updateVisibility(undefined, true);
    }
    if (this.deferredFrom && this._hass) {
      this.handOut(this.deferredFrom, this._hass);
      this.deferredFrom = undefined;
    }
  }

  private scheduleAggregate(): void {
    if (this.timers.aggregate) return;
    this.timers.aggregate = window.setTimeout(() => {
      this.timers.aggregate = 0;
      const hass = this._hass;
      if (!hass || this.displayOff) return;
      for (const entry of this.stack) if (entry.element.aggregate) entry.element.receive(hass);
    }, AGGREGATE_MS);
  }

  private viewVisible(hass: HomeAssistant, view: ViewConfig & { visible?: unknown }): boolean {
    const rule = view.visible;
    if (rule === undefined || rule === true) return true;
    if (rule === false) return false;
    if (Array.isArray(rule)) return rule.some((r) => (r as { user?: string }).user === hass.user?.id);
    return true;
  }

  private createPage(view: ViewConfig, i: number): Page {
    const hass = this._hass!;
    const element = document.createElement("section");
    element.className = "page";
    element.dataset.index = String(i);
    const home = view.cards.length === 1 && view.cards[0].type === HOME;
    const cards: WallViewCard[] = [];
    const slots: Slot[] = [];
    let bar: Page["bar"];
    if (!home) {
      const barElement = document.createElement("div");
      barElement.className = "bar";
      const ids = [view.temperature, view.humidity].filter((id): id is string => !!id);
      bar = {
        entities: () => ids,
        receive: () => bar!.render(),
        render: () => render(this.barTemplate(view), barElement),
      };
      bar.render();
      element.append(barElement);
      const strip = document.createElement("div");
      strip.className = "pstrip";
      render(html`${icon("unlink", 18)}<span>${t(hass.locale?.language, "connecting")}</span>`, strip);
      element.append(strip);
    }
    const six = view.tiles === 6 || view.cards.length > 4;
    const grid = document.createElement("div");
    grid.className = home ? "home" : `grid${six ? " six" : ""}`;
    for (const config of view.cards) {
      const slot = document.createElement("div");
      slot.className = "slot";
      const card = this.createCard(config, view);
      card.managed = true;
      card.compact = six && !isTall();
      card.offline = this.offline;
      if (config.type === HOME) this.latestCards.add(card);
      cards.push(card);
      const visibility = (config as CardConfig & { visibility?: unknown }).visibility;
      slots.push({ slot, card, visibility, deps: visibility ? dependencies(visibility) : undefined });
      slot.append(card);
      grid.append(slot);
    }
    element.append(grid);
    const zone = document.createElement("div");
    zone.className = "zone";
    element.append(zone);
    for (const s of slots) if (s.visibility) s.slot.hidden = !visible(hass, s.visibility);
    return { view, element, cards, slots, bar, home };
  }

  private barTemplate(view: ViewConfig) {
    const hass = this._hass!;
    const lang = hass.locale?.language;
    const temp = view.temperature ? hass.states[view.temperature] : undefined;
    const humidity = view.humidity ? hass.states[view.humidity] : undefined;
    const value =
      temp && Number.isFinite(Number(temp.state))
        ? html`<span class="temp">${numberFormat(lang, { minimumFractionDigits: 1, maximumFractionDigits: 1 }).format(Number(temp.state))}°</span>`
        : humidity && Number.isFinite(Number(humidity.state))
          ? html`<span class="temp">${icon("drop", 16)}${numberFormat(lang, { maximumFractionDigits: 0 }).format(Number(humidity.state))}\u00a0%</span>`
          : "";
    return html`<button class="title" data-index-open>${view.title}${icon("chevdown", 16)}</button>${value}<span class="time">${formatTime(hass)}</span>`;
  }

  private createCard(original: CardConfig, view: ViewConfig): WallViewCard {
    const config = DETAIL_CARDS.has(tagOf(String(original.type ?? "")) ?? "") ? { type: "custom:wallview-tile", entity: original.entity, name: original.name } : original;
    const tag = tagOf(String(config.type ?? ""));
    const created = tag && customElements.get(tag) ? document.createElement(tag) : undefined;
    const element = (isCard(created) ? created : document.createElement("wallview-unsupported")) as WallViewCard;
    element.areaName = view.area ? this._hass?.areas[view.area]?.name : undefined;
    try {
      element.setConfig(config);
    } catch (error) {
      const fallback = document.createElement("wallview-unsupported") as WallViewCard;
      fallback.setConfig({ type: String(config.type ?? "error"), message: String((error as Error).message ?? error) });
      return fallback;
    }
    return element;
  }

  private settle(): void {
    window.clearTimeout(this.timers.cancel);
    window.clearTimeout(this.timers.swipe);
    const was = this.swiping;
    this.swiping = false;
    if (was) this.resume();
    if (this.tickSkipped && !this.displayOff) {
      this.tickSkipped = false;
      for (const i of [this.current, this.restIndex()]) this.pages[i]?.bar?.render();
    }
    if (this.pendingPage !== this.current) this.activate(this.pendingPage);
    else if (this.deferredFrom && this._hass) {
      this.handOut(this.deferredFrom, this._hass);
      this.deferredFrom = undefined;
    }
  }

  private resume(): void {
    const paused = this.displayOff || this.swiping || this.stack.length > 0;
    for (const card of this.latestCards) {
      card.paused = paused;
      if (!paused) card.refresh();
    }
  }

  private watchDisplay(): void {
    this.display = undefined;
    const hass = this._hass;
    const device = this.settings.panel;
    if (!hass || !device || this.displaySearched === hass.entities) return;
    this.displaySearched = hass.entities;
    const entry = Object.values(hass.entities).find((e) => e.device_id === device && e.entity_id.startsWith("light."));
    if (!entry) return;
    const id = entry.entity_id;
    const watcher: Watcher = {
      entities: () => [id],
      receive: (h) => {
        const off = h.states[id]?.state === "off";
        if (off === this.displayOff) return;
        this.displayOff = off;
        this.toggleAttribute("data-display-off", off);
        window.dispatchEvent(new Event(GESTURE_RESET));
        this.stack.at(-1)?.element.setActive(!off);
        if (off) for (const card of this.latestCards) card.paused = true;
        else {
          if (this.swiping) this.tickSkipped = true;
          else {
            this.resume();
            for (const i of [this.current, this.restIndex()]) this.pages[i]?.bar?.render();
          }
          if (this.wanted) this.tryWanted();
        }
      },
    };
    this.display = watcher;
    watcher.receive(hass);
  }

  private activate(index: number): void {
    const hass = this._hass;
    if (!hass || !this.pages.length) return;
    index = Math.max(0, Math.min(index, this.pages.length - 1));
    const keep = new Set([index - 1, index, index + 1, this.restIndex()]);
    this.pages.forEach((page, i) => {
      const entering = keep.has(i) && !this.kept.has(i);
      const leaving = !keep.has(i) && this.kept.has(i);
      if (entering) {
        for (const card of page.cards) {
          this.index.watch(card);
          card.receive(hass);
        }
        if (page.bar) {
          this.index.watch(page.bar);
          page.bar.render();
        }
        this.updatePageVisibility(page);
      }
      if (leaving) {
        for (const card of page.cards) this.index.unwatch(card);
        if (page.bar) this.index.unwatch(page.bar);
      }
    });
    if (this.deferredFrom) {
      this.handOut(this.deferredFrom, hass);
      this.deferredFrom = undefined;
    }
    window.dispatchEvent(new Event(GESTURE_RESET));
    this.pages.forEach((page, i) => {
      for (const card of page.cards) {
        card.setActive(i === index || (page.home && Math.abs(i - index) === 1));
        if (page.home && i !== index && keep.has(i) && !this.kept.has(i)) card.refresh();
      }
    });
    if (!this.display && this.settings.panel) this.watchDisplay();
    if (index !== this.current && this.kept.has(index)) this.pages[index]?.bar?.render();
    this.kept = keep;
    this.current = index;
    this.pendingPage = index;
    this.toggleAttribute("on-home", !!this.pages[index]?.home);
    this.renderDots();
  }

  private updatePageVisibility(page: Page): void {
    for (const s of page.slots) if (s.visibility) this.showSlot(s.slot, visible(this._hass!, s.visibility));
  }

  private showSlot(slot: HTMLElement, shown: boolean): void {
    if (!shown && !slot.hidden) window.dispatchEvent(new CustomEvent(GESTURE_RESET, { detail: slot }));
    slot.hidden = !shown;
  }

  private updateVisibility(previous: HomeAssistant | undefined, timedOnly: boolean): void {
    const hass = this._hass!;
    for (const page of this.pages)
      for (const s of page.slots) {
        if (!s.visibility || !s.deps) continue;
        const changed = timedOnly ? s.deps.timed : !previous || s.deps.entities.some((id) => previous.states[id] !== hass.states[id]);
        if (changed) this.showSlot(s.slot, visible(hass, s.visibility));
      }
  }

  private minuteTick(): void {
    window.clearTimeout(this.timers.minute);
    const now = new Date();
    this.timers.minute = window.setTimeout(() => {
      if (!this.isConnected) return;
      this.tickSkipped = this.swiping || this.displayOff || this.stack.length > 0;
      if (!this.tickSkipped) {
        for (const i of [this.current, this.restIndex()]) {
          const page = this.pages[i];
          page?.bar?.render();
          if (page?.home && i !== this.current) for (const card of page.cards) card.refresh();
        }
        if (this._hass) this.updateVisibility(undefined, true);
      }
      this.minuteTick();
    }, 60_000 - (now.getSeconds() * 1000 + now.getMilliseconds()) + 20);
  }

  private renderDots(): void {
    const count = this.pages.length;
    const start = Math.max(0, Math.min(this.current - 3, count - 7));
    const shown = Array.from({ length: Math.min(7, count) }, (_, i) => start + i);
    render(
      html`${shown.map((i) => html`<i class=${i === this.current ? "on" : (i === start && start > 0) || (i === start + 6 && start + 7 < count) ? "sm" : ""}></i>`)}<span class="idx">${icon("grid", 16)}</span>`,
      this.dots,
    );
  }

  private signalReady(): void {
    if (this.ready) return;
    this.ready = true;
    const font = Promise.race([document.fonts?.load(FONT), new Promise((r) => window.setTimeout(r, FONT_WAIT_MS))]).catch(() => undefined);
    font.then(() =>
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          if (!this.isConnected) return;
          const url = withoutReadyHash(location.pathname + location.search + location.hash);
          history.replaceState(history.state, "", url + READY_HASH);
        }),
      ),
    );
  }
}

if (!customElements.get("wallview-panel-impl")) customElements.define("wallview-panel-impl", WallViewPanel);
