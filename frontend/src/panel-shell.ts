import { VERSION } from "./version";

type Impl = HTMLElement & Record<string, unknown>;

const ORDER = ["panel", "narrow", "route", "hass"];

let implLoaded = false;

export class WallViewPanelShell extends HTMLElement {
  static readonly version = VERSION;
  private impl?: Impl;
  private props = new Map<string, unknown>();

  get hass(): unknown {
    return this.props.get("hass");
  }

  set hass(value: unknown) {
    this.forward("hass", value);
  }

  set panel(value: unknown) {
    this.forward("panel", value);
  }

  set route(value: unknown) {
    this.forward("route", value);
  }

  set narrow(value: unknown) {
    this.forward("narrow", value);
  }

  private forward(key: string, value: unknown): void {
    this.props.set(key, value);
    if (this.impl) this.impl[key] = value;
  }

  private reloadOnce(reason: string): boolean {
    try {
      if (sessionStorage.getItem("wallview-shell-reload") === reason) return false;
      sessionStorage.setItem("wallview-shell-reload", reason);
    } catch {
      return false;
    }
    history.replaceState(history.state, "", location.pathname + location.search);
    location.reload();
    return true;
  }

  connectedCallback(): void {
    this.style.display = "block";
    if (this.impl) return;
    const configured = String((this.props.get("panel") as { config?: { version?: string } } | undefined)?.config?.version ?? "");
    if (configured && configured !== VERSION && !implLoaded && this.reloadOnce(`${VERSION}->${configured}`)) return;
    import("./panel")
      .then(() => {
        implLoaded = true;
        if (this.impl) return;
        const impl = document.createElement("wallview-panel-impl") as Impl;
        for (const key of ORDER) if (this.props.has(key)) impl[key] = this.props.get(key);
        this.impl = impl;
        this.append(impl);
      })
      .catch(() => {
        if (this.reloadOnce(`chunk:${VERSION}`)) return;
        this.textContent = "WallView could not load. Reload the page.";
      });
  }
}
