import { css, html, LitElement, nothing, type PropertyValues } from "lit";
import type { HomeAssistant } from "./hass";
import { t } from "./i18n";
import { icon } from "./icons";
import type { ViewConfig } from "./strategy";
import { background, tokens } from "./tokens";

interface Lovelace {
  editMode: boolean;
}

type CardElement = HTMLElement & { config?: { type?: string }; preview?: boolean };
type OptionsElement = HTMLElement & { hass?: HomeAssistant; lovelace?: Lovelace; path?: (string | number)[] };

export class WallViewView extends LitElement {
  static styles = [
    tokens,
    background,
    css`
      :host{display:block;padding:16px 0}
      .screen{position:relative;width:320px;min-height:320px;margin:0 auto;border-radius:8px;overflow:hidden;box-sizing:border-box}
      .bar{height:44px;margin-top:8px;display:flex;align-items:center;padding:0 14px;font-size:18px;font-weight:600}
      .grid{display:grid;grid-template-columns:1fr 1fr;grid-auto-rows:112px;gap:8px;padding:0 12px 36px}
      .home{height:320px}
      .grid>[hidden],.grid>.mark:has(>[hidden]),.grid>.mark:has(>*>[hidden]){display:none}
      .mark{position:relative;outline:2px dashed var(--wv-warning);outline-offset:-2px;border-radius:20px}
      .mark>span{position:absolute;left:8px;bottom:8px;padding:2px 8px;border-radius:8px;background:var(--wv-warning);color:var(--wv-surface);font-size:12px;font-weight:600;pointer-events:none}
      .add{display:flex;justify-content:center;margin-top:12px}
      .add button{display:flex;align-items:center;gap:6px;padding:8px 16px;border-radius:18px;border:1px solid var(--wv-card-line);background:var(--wv-card);color:var(--wv-text);font:inherit}
    `,
  ];

  static get properties() {
    return { lovelace: { attribute: false }, cards: { attribute: false }, isStrategy: { attribute: false }, index: { attribute: false }, path: { attribute: false } };
  }

  lovelace?: Lovelace;
  index?: number;
  path?: (string | number)[];
  cards: CardElement[] = [];
  badges: HTMLElement[] = [];
  sections: HTMLElement[] = [];
  isStrategy = false;
  narrow = false;
  private _hass?: HomeAssistant;
  private config?: ViewConfig;
  private wrappers = new WeakMap<CardElement, OptionsElement>();
  private marks = new WeakMap<CardElement, HTMLElement>();
  private items: HTMLElement[] = [];

  get hass(): HomeAssistant | undefined {
    return this._hass;
  }

  set hass(hass: HomeAssistant | undefined) {
    const first = !this._hass;
    this._hass = hass;
    for (const item of this.items) if (item.localName === "hui-card-options") (item as OptionsElement).hass = hass;
    if (first) this.requestUpdate();
  }

  setConfig(config: ViewConfig): void {
    this.config = config;
    this.requestUpdate();
  }

  private get editing(): boolean {
    return !!this.lovelace?.editMode && !this.isStrategy;
  }

  private basePath(): (string | number)[] {
    return this.path ?? [this.index ?? 0];
  }

  willUpdate(changed: PropertyValues): void {
    if (!changed.has("cards") && !changed.has("lovelace") && !changed.has("isStrategy") && this.items.length === this.cards.length) return;
    const editing = this.editing;
    const unsupported = t(this._hass?.locale?.language, "not_on_panel");
    this.items = this.cards.map((card, i) => {
      const type = String(card.config?.type ?? "");
      let item: HTMLElement = card;
      if (!editing) card.preview = false;
      else {
        let options = this.wrappers.get(card);
        if (!options) {
          options = document.createElement("hui-card-options") as OptionsElement;
          this.wrappers.set(card, options);
        }
        options.hass = this._hass;
        options.lovelace = this.lovelace;
        options.path = [...this.basePath(), "cards", i];
        card.preview = true;
        if (card.parentElement !== options) options.appendChild(card);
        item = options;
      }
      if (!type || type.startsWith("custom:wallview-")) return item;
      let mark = this.marks.get(card);
      if (!mark) {
        mark = document.createElement("div");
        mark.className = "mark";
        mark.append(document.createElement("span"));
        this.marks.set(card, mark);
      }
      mark.lastElementChild!.textContent = unsupported;
      if (item.parentElement !== mark) mark.insertBefore(item, mark.lastElementChild);
      return mark;
    });
  }

  private addCard(): void {
    this.dispatchEvent(new CustomEvent("ll-create-card", { detail: { path: [...this.basePath(), "cards"] }, bubbles: true, composed: true }));
  }

  render() {
    if (!this.config) return nothing;
    const home = this.config.cards?.length === 1 && this.config.cards[0].type === "custom:wallview-home";
    return html`<div class="screen wv-bg">
        ${home ? html`<div class="home">${this.items}</div>` : html`<div class="bar">${this.config.title}</div><div class="grid">${this.items}</div>`}
      </div>
      ${this.editing ? html`<div class="add"><button @click=${this.addCard}>${icon("plus", 18)}${this._hass?.localize("ui.panel.lovelace.editor.edit_card.add") || "Add card"}</button></div>` : nothing}`;
  }
}
