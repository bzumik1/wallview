import { css, html, LitElement, nothing } from "lit";
import type { HomeAssistant } from "./hass";
import { t } from "./i18n";
import { icon } from "./icons";
import type { ViewConfig } from "./strategy";
import { background, tokens } from "./tokens";

interface Lovelace {
  editMode: boolean;
}

export class WallViewView extends LitElement {
  static styles = [
    tokens,
    background,
    css`
      :host {
        display: block;
        padding: 16px 0;
      }
      .screen {
        position: relative;
        width: 320px;
        height: 320px;
        margin: 0 auto;
        border-radius: 8px;
        overflow: hidden;
      }
      .bar {
        position: absolute;
        left: 0;
        right: 0;
        top: 0;
        height: 52px;
        display: flex;
        align-items: center;
        padding: 0 14px;
        font-size: 18px;
        font-weight: 600;
      }
      .grid {
        position: absolute;
        left: 12px;
        right: 12px;
        top: 52px;
        height: 232px;
        display: grid;
        grid-template-columns: 1fr 1fr;
        grid-auto-rows: 112px;
        gap: 8px;
      }
      .home {
        position: absolute;
        inset: 0;
      }
      .mark {
        position: relative;
      }
      .mark::after {
        content: attr(data-label);
        position: absolute;
        left: 6px;
        bottom: 6px;
        padding: 2px 6px;
        border-radius: 6px;
        background: rgba(245, 158, 11, 0.9);
        color: #1f1300;
        font-size: 11px;
        font-weight: 600;
      }
      .add {
        display: flex;
        justify-content: center;
        margin-top: 12px;
      }
      .add button {
        display: flex;
        align-items: center;
        gap: 6px;
        padding: 8px 16px;
        border-radius: 18px;
        border: 1px solid var(--wv-card-line);
        background: var(--wv-card);
        color: var(--wv-text);
        font: inherit;
      }
      .edit .grid {
        position: static;
        height: auto;
        padding: 52px 12px 12px;
      }
      .edit.screen {
        height: auto;
        min-height: 320px;
      }
    `,
  ];

  hass?: HomeAssistant;
  lovelace?: Lovelace;
  index?: number;
  path?: (string | number)[];
  cards: HTMLElement[] = [];
  badges: HTMLElement[] = [];
  isStrategy = false;
  narrow = false;
  private config?: ViewConfig;

  static get properties() {
    return { hass: { attribute: false }, lovelace: { attribute: false }, cards: { attribute: false }, isStrategy: { attribute: false } };
  }

  setConfig(config: ViewConfig): void {
    this.config = config;
  }

  private wrap(card: HTMLElement, i: number) {
    const type = String((card as unknown as { config?: { type?: string } }).config?.type ?? card.getAttribute("type") ?? "");
    const inner = (card as unknown as { _element?: HTMLElement })._element ?? card.firstElementChild ?? card;
    const supported = inner.localName?.startsWith("wallview-") || type.startsWith("custom:wallview-");
    const label = supported ? "" : t(this.hass?.locale?.language, "not_on_panel");
    if (!this.lovelace?.editMode || this.isStrategy) return html`<div class=${label ? "mark" : ""} data-label=${label}>${card}</div>`;
    const options = document.createElement("hui-card-options") as HTMLElement & Record<string, unknown>;
    options.hass = this.hass;
    options.lovelace = this.lovelace;
    options.path = [...(this.path ?? [this.index ?? 0]), "cards", i];
    (card as unknown as { preview?: boolean }).preview = true;
    options.appendChild(card);
    return html`<div class=${label ? "mark" : ""} data-label=${label}>${options}</div>`;
  }

  private addCard(): void {
    this.dispatchEvent(new CustomEvent("ll-create-card", { detail: { path: [...(this.path ?? [this.index ?? 0]), "cards"] }, bubbles: true, composed: true }));
  }

  render() {
    if (!this.config) return nothing;
    const edit = !!this.lovelace?.editMode && !this.isStrategy;
    const isHome = this.config.cards?.length === 1 && this.config.cards[0].type === "custom:wallview-home";
    return html`<div class="screen wv-bg${edit ? " edit" : ""}">
        ${isHome ? html`<div class="home">${this.cards.map((c, i) => this.wrap(c, i))}</div>` : html`<div class="bar">${this.config.title}</div><div class="grid">${this.cards.map((c, i) => this.wrap(c, i))}</div>`}
      </div>
      ${edit ? html`<div class="add"><button @click=${this.addCard}>${icon("plus", 18)}${this.hass?.localize("ui.panel.lovelace.editor.edit_card.add") || "Add card"}</button></div>` : nothing}`;
  }
}
