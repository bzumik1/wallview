import { css, html, nothing } from "lit";
import { t } from "../i18n";
import { icon } from "../icons";
import { HOLD_MS, WallViewDetail } from "./shared";

export class WallViewLockDetail extends WallViewDetail {
  static styles = [
    ...WallViewDetail.styles,
    css`
      .state{position:absolute;left:0;right:0;top:70px;display:flex;flex-direction:column;align-items:center;gap:8px}
      .state .ico{width:88px;height:88px;border-radius:44px;display:grid;place-items:center;background:rgba(var(--wv-success-rgb),.18);color:var(--wv-success)}
      .state .ico.open{background:rgba(var(--wv-warning-rgb),.18);color:var(--wv-warning)}
      .state .word{font-size:22px;font-weight:600}
      .act{position:absolute;left:40px;right:40px;top:236px;height:60px}
      .hint{position:absolute;left:0;right:0;top:300px;text-align:center;font-size:13px;color:var(--wv-text-2)}
      .hint.warn{color:var(--wv-warning)}
    `,
  ];

  protected failureInHeader = false;
  private action?: "lock" | "unlock";

  protected onHold(action: string): void {
    const s = this.stateObj;
    if (!s || !this.hass || this.disconnected || this.expect.has("hold") || (action !== "lock" && action !== "unlock")) return;
    if (s.attributes.code_format) {
      this.dispatchEvent(new CustomEvent("hass-more-info", { bubbles: true, composed: true, detail: { entityId: s.entity_id } }));
      return;
    }
    const id = s.entity_id;
    const reached = action === "lock" ? ["locking", "locked"] : ["unlocking", "unlocked", "opening", "open"];
    this.action = action;
    this.expect.set("hold", (h) => reached.includes(h.states[id]?.state ?? ""));
    this.hass.callService("lock", action, {}, { entity_id: id }).catch(() => this.expect.fail("hold"));
  }

  protected resetState(): void {
    super.resetState();
    this.action = undefined;
  }

  render() {
    const s = this.stateObj;
    const hass = this.hass;
    if (!s || !hass) return nothing;
    const lang = hass.locale?.language;
    const locked = s.state === "locked";
    const holding = this.expect.has("hold");
    const action = holding && this.action ? this.action : locked ? "unlock" : "lock";
    const word = holding ? t(lang, action === "lock" ? "locking" : "unlocking") : hass.formatEntityState ? hass.formatEntityState(s) : s.state;
    const unavailable = s.state === "unavailable" || this.showsOffline;
    const failed = this.expect.failed;
    return html`<div class="wv-bg" style="position:absolute;inset:0"></div>
      ${this.header()}
      <div class="state"><div class="ico${locked ? "" : " open"}">${icon(locked ? "lock" : "unlock", 40)}</div><div class="word${holding ? " pending" : ""}">${word}</div></div>
      <button class="btn act${holding ? " done" : ""}" data-press="noop" data-hold=${String(HOLD_MS)} data-action=${action} ?disabled=${unavailable || holding}><i class="fill" style="--hold:${HOLD_MS}ms"></i>${icon(holding ? "check" : action)}<span>${t(lang, action)}</span></button>
      <div class="hint${failed ? " warn" : ""}">${failed ? t(lang, "not_responding") : t(lang, "hold")}</div>`;
  }
}
