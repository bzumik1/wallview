import { css, html, nothing } from "lit";
import { t } from "../i18n";
import { icon } from "../icons";
import { HOLD_MS, WallViewDetail } from "./shared";

export class WallViewLockDetail extends WallViewDetail {
  static styles = [
    ...WallViewDetail.styles,
    css`
      .state{position:absolute;left:0;right:0;top:70px;display:flex;flex-direction:column;align-items:center;gap:8px}
      .state .ico{width:88px;height:88px;border-radius:44px;display:grid;place-items:center;background:rgba(34,197,94,.18);color:var(--wv-success)}
      .state .ico.open{background:rgba(245,158,11,.18);color:var(--wv-warning)}
      .state .word{font-size:22px;font-weight:600}
      .act{position:absolute;left:40px;right:40px;top:236px;height:60px}
      .hint{position:absolute;left:0;right:0;top:300px;text-align:center;font-size:13px;color:var(--wv-text-2)}
    `,
  ];

  private result = "";

  protected onHold(action: string): void {
    const s = this.stateObj;
    if (!s || !this.hass || this.disconnected) return;
    this.hass.callService("lock", action, {}, { entity_id: s.entity_id }).then(
      () => ((this.result = ""), this.requestUpdate()),
      () => ((this.result = t(this.hass?.locale?.language, "not_responding")), this.requestUpdate()),
    );
  }

  render() {
    const s = this.stateObj;
    const hass = this.hass;
    if (!s || !hass) return nothing;
    const lang = hass.locale?.language;
    const locked = s.state === "locked";
    const action = locked ? "unlock" : "lock";
    const word = hass.formatEntityState ? hass.formatEntityState(s) : s.state;
    const unavailable = s.state === "unavailable" || this.disconnected;
    return html`<div class="wv-bg" style="position:absolute;inset:0"></div>
      ${this.header()}
      <div class="state"><div class="ico${locked ? "" : " open"}">${icon(locked ? "lock" : "unlock", 40)}</div><div class="word">${word}</div></div>
      <button class="btn act" data-press="noop" data-hold=${String(HOLD_MS)} data-action=${action} ?disabled=${unavailable}><i class="fill" style="--hold:${HOLD_MS}ms"></i>${icon(locked ? "unlock" : "lock")}<span>${t(lang, locked ? "unlock" : "lock")}</span></button>
      <div class="hint${this.result ? " warn" : ""}">${this.result || t(lang, "hold")}</div>`;
  }
}
