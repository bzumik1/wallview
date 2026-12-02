import { domainOf, type HomeAssistant } from "./hass";
import { reloadOnce, VERSION } from "./version";

type Impl = HTMLElement & { setConfig(config: unknown): void; hass?: HomeAssistant };

export const loadDetails = (): Promise<unknown> => import("./details/index");

export const lazyDetail = (tag: string, domain: string): CustomElementConstructor =>
  class extends HTMLElement {
    private impl?: Impl;
    private config?: { entity: string };
    private _hass?: HomeAssistant;

    static getStubConfig(hass: HomeAssistant) {
      return { type: `custom:${tag}`, entity: Object.keys(hass.states).find((id) => domainOf(id) === domain) ?? "" };
    }

    static getConfigForm() {
      return { schema: [{ name: "entity", required: true, selector: { entity: { domain } } }, { name: "name", selector: { text: {} } }] };
    }

    setConfig(config: { entity: string }): void {
      if (!config?.entity) throw new Error("entity is required");
      this.config = config;
      this.impl?.setConfig(config);
    }

    get hass(): HomeAssistant | undefined {
      return this._hass;
    }

    set hass(hass: HomeAssistant | undefined) {
      this._hass = hass;
      if (this.impl) this.impl.hass = hass;
    }

    getCardSize(): number {
      return 6;
    }

    getGridOptions(): Record<string, number> {
      return { columns: 12, rows: 6, min_columns: 6, min_rows: 6 };
    }

    connectedCallback(): void {
      this.style.cssText = "display:block;position:relative;height:320px;max-width:320px;margin:0 auto;border-radius:12px;overflow:hidden";
      if (this.impl) return;
      loadDetails().then(
        () => {
          if (this.impl) return;
          const impl = document.createElement(`${tag}-impl`) as Impl;
          if (this.config) impl.setConfig(this.config);
          impl.hass = this._hass;
          this.impl = impl;
          this.append(impl);
        },
        () => {
          if (!reloadOnce(`details:${VERSION}`)) this.textContent = "WallView could not load. Reload the page.";
        },
      );
    }
  };
