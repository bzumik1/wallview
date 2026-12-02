import { html, nothing } from "lit";
import { t } from "../i18n";
import { icon } from "../icons";
import type { CardConfig } from "../strategy";
import { tileStyles, tokens } from "../tokens";
import { WallViewCard } from "./base";

export class WallViewUnsupported extends WallViewCard<CardConfig> {
  static styles = [tokens, tileStyles];

  entities(): readonly string[] {
    return [];
  }

  protected validate(): void {}

  render() {
    if (!this.config) return nothing;
    const message = typeof this.config.message === "string" ? this.config.message : t(this.hass?.locale?.language, "not_on_panel");
    return html`<div class="tile flat"><div class="ico">${icon("offc")}</div><div class="name">${String(this.config.type ?? "")}</div><div class="l3">${message}</div></div>`;
  }
}
