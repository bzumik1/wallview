import { VERSION } from "./version";

type Impl = HTMLElement & Record<string, unknown>;

const ORDER = ["panel", "narrow", "route", "hass"];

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

  connectedCallback(): void {
    this.style.display = "block";
    if (this.impl) return;
    import("./panel").then(() => {
      if (this.impl) return;
      const impl = document.createElement("wallview-panel-impl") as Impl;
      for (const key of ORDER) if (this.props.has(key)) impl[key] = this.props.get(key);
      this.impl = impl;
      this.append(impl);
    });
  }
}
