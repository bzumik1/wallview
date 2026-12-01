import { html, render } from "lit";
import type { WallViewCard } from "./cards/base";
import type { HomeAssistant, PanelInfo } from "./hass";
import { t } from "./i18n";
import { icon } from "./icons";
import { atRest, guardKey, READY_HASH, reloadReason, withoutReadyHash } from "./rest";
import { generateDashboard, type CardConfig, type DashboardConfig, type PanelSettings, type ViewConfig } from "./strategy";
import { panelStyles } from "./panel-styles";
import { registriesChanged, UpdateIndex } from "./updates";
import { conditionEntities, visible } from "./visibility";
import { VERSION } from "./version";

const STRATEGY = "custom:wallview";
const FONT_WAIT_MS = 3000;
const REGENERATE_MS = 2000;
const RETURN_AFTER_UNMOUNT_MS = 30_000;
const DEFAULT_SETTINGS: PanelSettings = { rest_page: "home", return_home_after: 120, hold_scenes: [] };

interface Page {
  view: ViewConfig;
  element: HTMLElement;
  cards: WallViewCard[];
  slots: { slot: HTMLElement; card: WallViewCard; visibility?: unknown }[];
}

type LovelaceConfig = { strategy?: Record<string, unknown>; views?: ViewConfig[]; wallview?: Partial<PanelSettings> };

const tagOf = (type: string): string | undefined => (type.startsWith("custom:wallview-") ? type.slice(7) : undefined);

export class WallViewPanel extends HTMLElement {
  private _hass?: HomeAssistant;
  private _panel?: PanelInfo;
  private root: ShadowRoot;
  private pager!: HTMLElement;
  private dots!: HTMLElement;
  private strip!: HTMLElement;
  private pages: Page[] = [];
  private index = new UpdateIndex<WallViewCard>();
  private current = 0;
  private pendingPage = 0;
  private observer?: IntersectionObserver;
  private settings: PanelSettings = DEFAULT_SETTINGS;
  private source?: LovelaceConfig;
  private generatedJson = "";
  private loading?: Promise<void>;
  private unsubscribe?: () => void;
  private regenerateTimer = 0;
  private returnTimer = 0;
  private disconnectTimer = 0;
  private lastTouch = Date.now();
  private pointerDown = false;
  private pendingCommands = 0;
  private versionAtLoad?: string;
  private waitingSince = 0;
  private wanted?: "rebuild" | "reload";
  private ready = false;
  private savedUrl = "";
  private themed = false;
  private unmountListener?: () => void;

  constructor() {
    super();
    this.root = this.attachShadow({ mode: "open" });
  }

  get hass(): HomeAssistant | undefined {
    return this._hass;
  }

  set hass(hass: HomeAssistant) {
    const previous = this._hass;
    this._hass = hass;
    if (!this.pager) return;
    if (!previous) {
      this.load();
      this.theme();
    }
    this.connection(hass.connected);
    if (this.source?.strategy && registriesChanged(previous, hass)) this.scheduleRegenerate();
    for (const card of this.index.changed(previous, hass)) card.hass = hass;
    this.updateVisibility(previous);
  }

  set panel(panel: PanelInfo) {
    this._panel = panel;
    const version = String(panel?.config?.version ?? "");
    if (!version) return;
    if (this.versionAtLoad === undefined) this.versionAtLoad = version;
    let guard: string | null = null;
    try {
      guard = sessionStorage.getItem("wallview-reload");
    } catch {
      guard = null;
    }
    const reason = reloadReason({ builtIn: VERSION, atLoad: this.versionAtLoad, current: version, guard });
    if (reason) {
      if (reason === "stale-bundle") {
        try {
          sessionStorage.setItem("wallview-reload", guardKey(VERSION, this.versionAtLoad));
        } catch {
          return;
        }
      }
      this.want("reload");
    }
  }

  set route(_route: unknown) {}

  set narrow(_narrow: boolean) {}

  connectedCallback(): void {
    window.clearTimeout(this.disconnectTimer);
    this.unmountListener?.();
    this.unmountListener = undefined;
    if (this.pager) return;
    this.savedUrl = withoutReadyHash(location.pathname + location.search);
    render(
      html`<style>${panelStyles}</style>
        <div class="wv-bg bg"></div>
        <div class="pager" id="pager"></div>
        <div class="dots" id="dots"></div>
        <div class="strip" id="strip" hidden>${icon("unlink", 18)}<span></span></div>`,
      this.root,
    );
    this.pager = this.root.getElementById("pager")!;
    this.dots = this.root.getElementById("dots")!;
    this.strip = this.root.getElementById("strip")!;
    this.addEventListener("contextmenu", (e) => e.preventDefault());
    this.addEventListener("pointerdown", () => {
      this.pointerDown = true;
      this.touched();
    });
    window.addEventListener("pointerup", this.pointerUp);
    window.addEventListener("pointercancel", this.pointerUp);
    this.addEventListener("wallview-pending", (e) => {
      this.pendingCommands = Math.max(0, this.pendingCommands + ((e as CustomEvent).detail?.delta ?? 0));
    });
    this.pager.addEventListener("click", (e) => {
      if ((e.target as HTMLElement).classList.contains("zone")) this.dispatchEvent(new CustomEvent("wallview-index", { bubbles: true, composed: true }));
    });
    if ("onscrollend" in window) this.pager.addEventListener("scrollend", () => this.settle());
    else {
      let timer = 0;
      this.pager.addEventListener("scroll", () => {
        window.clearTimeout(timer);
        timer = window.setTimeout(() => this.settle(), 120);
      }, { passive: true });
    }
    if (this._hass) {
      this.load();
      this.theme();
    }
  }

  disconnectedCallback(): void {
    this.observer?.disconnect();
    window.clearTimeout(this.regenerateTimer);
    window.clearTimeout(this.returnTimer);
    window.removeEventListener("pointerup", this.pointerUp);
    window.removeEventListener("pointercancel", this.pointerUp);
    this.unsubscribe?.();
    this.unsubscribe = undefined;
    this.index.clear();
    for (const page of this.pages) for (const card of page.cards) card.setActive(false);
    if (!this.settings.panel || location.pathname.startsWith("/wallview")) return;
    let last = Date.now();
    const touch = () => (last = Date.now());
    window.addEventListener("pointerdown", touch, { passive: true });
    this.unmountListener = () => window.removeEventListener("pointerdown", touch);
    const check = () => {
      if (location.pathname.startsWith("/wallview")) return this.unmountListener?.();
      if (Date.now() - last < RETURN_AFTER_UNMOUNT_MS) {
        this.disconnectTimer = window.setTimeout(check, RETURN_AFTER_UNMOUNT_MS - (Date.now() - last));
        return;
      }
      this.unmountListener?.();
      history.pushState(null, "", this.savedUrl);
      window.dispatchEvent(new CustomEvent("location-changed", { detail: { replace: false } }));
    };
    this.disconnectTimer = window.setTimeout(check, RETURN_AFTER_UNMOUNT_MS);
  }

  private pointerUp = (): void => {
    this.pointerDown = false;
    this.touched();
    if (this.wanted) this.tryWanted();
  };

  private touched(): void {
    this.lastTouch = Date.now();
    window.clearTimeout(this.returnTimer);
    const after = this.settings.return_home_after;
    if (after > 0) this.returnTimer = window.setTimeout(() => this.returnToRest(), after * 1000);
  }

  private returnToRest(): void {
    if (this.pointerDown || this.pendingCommands) {
      this.returnTimer = window.setTimeout(() => this.returnToRest(), 5000);
      return;
    }
    if (history.state?.dialog) history.back();
    this.dispatchEvent(new CustomEvent("wallview-close-overlays", { bubbles: true, composed: true }));
    const rest = this.settings.rest_page === "panel" ? this.pages.findIndex((p) => p.view.area === this.settings.panel_area) : 0;
    this.jump(Math.max(0, rest));
  }

  jump(page: number): void {
    this.activate(page);
    requestAnimationFrame(() => this.pager.scrollTo({ left: page * this.pager.clientWidth, behavior: "instant" as ScrollBehavior }));
  }

  private connection(connected: boolean): void {
    window.clearTimeout(this.strip.dataset.timer ? Number(this.strip.dataset.timer) : 0);
    if (connected) {
      this.strip.hidden = true;
      this.pager.classList.remove("dim");
      return;
    }
    this.strip.querySelector("span")!.textContent = t(this._hass?.locale?.language, "connecting");
    this.strip.dataset.timer = String(
      window.setTimeout(() => {
        this.strip.hidden = false;
        this.pager.classList.add("dim");
      }, 2000),
    );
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

  private load(): void {
    if (this.loading || !this._hass) return;
    const hass = this._hass;
    const urlPath = this.dashboardPath();
    this.loading = (async () => {
      let config: LovelaceConfig = { strategy: { type: STRATEGY } };
      if (urlPath) {
        try {
          config = await hass.connection.sendMessagePromise<LovelaceConfig>({ type: "lovelace/config", url_path: urlPath, force: false });
        } catch {
          config = { strategy: { type: STRATEGY } };
        }
        if (!this.unsubscribe) {
          this.unsubscribe = await hass.connection.subscribeEvents((event) => {
            if ((event as { data?: { url_path?: string } }).data?.url_path === urlPath) this.reloadConfig();
          }, "lovelace_updated");
        }
      }
      this.source = config;
      this.build(this.generate());
    })().finally(() => (this.loading = undefined));
  }

  private reloadConfig(): void {
    this.source = undefined;
    this.want("rebuild");
  }

  private generate(): DashboardConfig | { message: string } {
    const hass = this._hass!;
    const config = this.source ?? { strategy: { type: STRATEGY } };
    const panel = new URLSearchParams(location.search).get("panel") ?? undefined;
    if (config.strategy) {
      if (config.strategy.type !== STRATEGY) return { message: `Strategy ${String(config.strategy.type)} is not supported on the panel` };
      return generateDashboard({ ...config.strategy, ...(panel ? { panel } : {}) }, hass);
    }
    return { title: "WallView", views: config.views ?? [], wallview: { ...DEFAULT_SETTINGS, ...(config.wallview ?? {}), ...(panel ? { panel } : {}) } };
  }

  private scheduleRegenerate(): void {
    window.clearTimeout(this.regenerateTimer);
    this.regenerateTimer = window.setTimeout(() => {
      const idle = (window as unknown as { requestIdleCallback?: (cb: () => void) => void }).requestIdleCallback ?? ((cb: () => void) => window.setTimeout(cb, 0));
      idle(() => {
        const next = this.generate();
        if (JSON.stringify(next) !== this.generatedJson) this.want("rebuild");
      });
    }, REGENERATE_MS);
  }

  private want(what: "rebuild" | "reload"): void {
    if (this.wanted !== "reload") this.wanted = what;
    if (!this.waitingSince) this.waitingSince = Date.now();
    this.tryWanted();
  }

  private tryWanted(): void {
    if (!this.wanted) return;
    const rest = atRest({
      now: Date.now(),
      lastTouch: this.lastTouch,
      pointerDown: this.pointerDown,
      overlayOpen: !!this.root.querySelector(".overlay.open"),
      intercomOpen: false,
      pendingCommands: this.pendingCommands,
      displayOff: false,
      waitingSince: this.waitingSince,
    });
    if (!rest) {
      window.setTimeout(() => this.tryWanted(), 5000);
      return;
    }
    const what = this.wanted;
    this.wanted = undefined;
    this.waitingSince = 0;
    if (what === "reload") {
      if (history.state?.dialog) history.back();
      history.replaceState(history.state, "", withoutReadyHash(location.pathname + location.search + location.hash));
      location.reload();
      return;
    }
    if (!this.source) return this.load();
    this.build(this.generate());
  }

  private build(result: DashboardConfig | { message: string }): void {
    const hass = this._hass!;
    const area = this.pages[this.current]?.view.area;
    this.observer?.disconnect();
    this.index.clear();
    this.pages = [];
    this.pager.replaceChildren();
    if ("message" in result) {
      this.pager.innerHTML = `<section class="page message"></section>`;
      this.pager.firstElementChild!.textContent = result.message;
      this.signalReady();
      return;
    }
    this.generatedJson = JSON.stringify(result);
    this.settings = { ...DEFAULT_SETTINGS, ...result.wallview };
    const views = result.views.filter((view) => this.viewVisible(hass, view));
    this.observer = new IntersectionObserver((entries) => {
      for (const entry of entries) if (entry.isIntersecting && entry.intersectionRatio >= 0.5) this.pendingPage = Number((entry.target as HTMLElement).dataset.index);
    }, { root: this.pager, threshold: [0.5] });
    views.forEach((view, i) => {
      const page = this.createPage(view, i);
      this.pages.push(page);
      this.pager.append(page.element);
      this.observer!.observe(page.element);
    });
    this.renderDots();
    const restore = area ? this.pages.findIndex((p) => p.view.area === area) : 0;
    this.current = -1;
    this.jump(Math.max(0, restore));
    this.touched();
    this.signalReady();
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
    const isHome = view.cards.length === 1 && view.cards[0].type === "custom:wallview-home";
    const cards: WallViewCard[] = [];
    const slots: Page["slots"] = [];
    if (!isHome) {
      const bar = document.createElement("div");
      bar.className = "bar";
      render(this.barTemplate(view), bar);
      element.append(bar);
    }
    const grid = document.createElement("div");
    grid.className = isHome ? "home" : `grid${view.cards.length > 4 ? " six" : ""}`;
    for (const config of view.cards) {
      const slot = document.createElement("div");
      slot.className = "slot";
      const card = this.createCard(config, view);
      cards.push(card);
      slots.push({ slot, card, visibility: (config as CardConfig & { visibility?: unknown }).visibility });
      slot.append(card);
      grid.append(slot);
    }
    element.append(grid);
    const zone = document.createElement("div");
    zone.className = "zone";
    element.append(zone);
    for (const s of slots) s.slot.hidden = !visible(hass, s.visibility);
    return { view, element, cards, slots };
  }

  private barTemplate(view: ViewConfig) {
    const hass = this._hass!;
    const temp = view.temperature ? hass.states[view.temperature] : undefined;
    const humidity = view.humidity ? hass.states[view.humidity] : undefined;
    const number = (value: string, digits: number) => new Intl.NumberFormat(hass.locale.language, { maximumFractionDigits: digits, minimumFractionDigits: digits }).format(Number(value));
    const tempText =
      temp && Number.isFinite(Number(temp.state)) ? `${number(temp.state, 1)}°` : humidity && Number.isFinite(Number(humidity.state)) ? `${number(humidity.state, 0)} %` : "";
    const time = new Intl.DateTimeFormat(hass.locale.language, { hour: "numeric", minute: "2-digit", hour12: hass.locale.time_format === "12" }).format(new Date());
    return html`<button class="title" data-index-open>${view.title}${icon("chevdown", 16)}</button><span class="temp">${tempText}</span><span class="time">${time}</span>`;
  }

  private createCard(config: CardConfig, view: ViewConfig): WallViewCard {
    const tag = tagOf(String(config.type ?? ""));
    const element = (tag && customElements.get(tag) ? document.createElement(tag) : document.createElement("wallview-unsupported")) as WallViewCard;
    element.areaName = view.area ? this._hass?.areas[view.area]?.name : undefined;
    try {
      element.setConfig(config);
    } catch (error) {
      const fallback = document.createElement("wallview-unsupported") as WallViewCard;
      fallback.setConfig({ type: "error", message: String((error as Error).message ?? error) });
      return fallback;
    }
    return element;
  }

  private settle(): void {
    if (this.pendingPage !== this.current) this.activate(this.pendingPage);
  }

  private activate(index: number): void {
    const hass = this._hass;
    if (!hass || !this.pages.length) return;
    const keep = new Set([index - 1, index, index + 1]);
    if (this.settings.rest_page === "home") keep.add(0);
    this.index.clear();
    this.pages.forEach((page, i) => {
      const active = keep.has(i);
      for (const card of page.cards) {
        card.setActive(i === index);
        if (!active) continue;
        this.index.watch(card);
        if (card.hass !== hass) card.hass = hass;
      }
      if (active && page.view.cards[0]?.type !== "custom:wallview-home") {
        const bar = page.element.querySelector(".bar");
        if (bar) render(this.barTemplate(page.view), bar as HTMLElement);
      }
    });
    this.current = index;
    this.pendingPage = index;
    this.renderDots();
  }

  private updateVisibility(previous: HomeAssistant | undefined): void {
    const hass = this._hass!;
    for (const page of this.pages)
      for (const s of page.slots) {
        if (!s.visibility) continue;
        const ids = conditionEntities(s.visibility);
        if (previous && ids.every((id) => previous.states[id] === hass.states[id])) continue;
        s.slot.hidden = !visible(hass, s.visibility);
      }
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
    const font = Promise.race([document.fonts.load('16px "WallView Inter"'), new Promise((r) => window.setTimeout(r, FONT_WAIT_MS))]).catch(() => undefined);
    font.then(() =>
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          const url = withoutReadyHash(location.pathname + location.search + location.hash);
          history.replaceState(history.state, "", url + READY_HASH);
        }),
      ),
    );
  }
}
