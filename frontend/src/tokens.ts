import { css } from "lit";

export const tokens = css`
  :host {
    --wv-primary: #0a84ff;
    --wv-primary-light: #5ac8ff;
    --wv-primary-dark: #003dff;
    --wv-surface: #0f172a;
    --wv-elevated: #1e293b;
    --wv-border: #2e3a4d;
    --wv-text: #f8fafc;
    --wv-text-2: #94a3b8;
    --wv-accent: #22d3ee;
    --wv-success: #22c55e;
    --wv-warning: #f59e0b;
    --wv-error: #ef4444;
    --wv-warm: #fbbf24;
    --wv-heat: #f97316;
    --wv-media: #8b5cf6;
    --wv-card: rgba(30, 41, 59, 0.66);
    --wv-card-line: rgba(148, 163, 184, 0.22);
    --wv-font: "WallView Inter", "Inter", system-ui, sans-serif;
    font-family: var(--wv-font);
    font-variant-numeric: tabular-nums;
    color: var(--wv-text);
    -webkit-font-smoothing: antialiased;
    -webkit-tap-highlight-color: transparent;
    user-select: none;
    -webkit-user-select: none;
    -webkit-touch-callout: none;
  }
`;

export const background = css`
  .wv-bg {
    background:
      radial-gradient(260px 200px at 8% 108%, rgba(10, 132, 255, 0.3), rgba(10, 132, 255, 0) 70%),
      radial-gradient(240px 170px at 100% 96%, rgba(0, 61, 255, 0.22), rgba(0, 61, 255, 0) 70%),
      radial-gradient(220px 160px at 96% -8%, rgba(34, 211, 238, 0.1), rgba(34, 211, 238, 0) 70%),
      linear-gradient(180deg, #0d1526, #0f172a 60%, #0e1830);
  }
`;

export const tileStyles = css`
  :host {
    display: block;
    height: 100%;
    min-height: 104px;
    contain: content;
  }
  :host([compact]) {
    min-height: 0;
  }
  .tile {
    position: relative;
    box-sizing: border-box;
    height: 100%;
    border-radius: 20px;
    background: var(--wv-card);
    border: 1px solid var(--wv-card-line);
    padding: 12px;
    overflow: hidden;
    display: flex;
    flex-direction: column;
    cursor: pointer;
  }
  .tile.flat {
    background: transparent;
    border-style: dashed;
    cursor: default;
  }
  [data-pressed]::after {
    content: "";
    position: absolute;
    inset: 0;
    border-radius: inherit;
    background: rgba(255, 255, 255, 0.08);
    pointer-events: none;
  }
  .more[data-pressed]::after {
    display: none;
  }
  .more[data-pressed] span {
    background: rgba(148, 163, 184, 0.3);
  }
  .tile.compact {
    flex-direction: row;
    align-items: center;
    gap: 10px;
    padding: 10px 12px;
    border-radius: 16px;
  }
  .compact .txt {
    min-width: 0;
    flex: 1;
  }
  .compact .name {
    margin: 0;
    font-size: 14px;
    line-height: 18px;
  }
  .compact .val {
    font-size: 18px;
    line-height: 22px;
  }
  .compact .val.txt,
  .compact .val.warn {
    font-size: 14px;
  }
  .meta {
    margin-left: auto;
    font-size: 16px;
    font-weight: 500;
    color: var(--wv-text-2);
    white-space: nowrap;
  }
  .ico {
    width: 36px;
    height: 36px;
    border-radius: 18px;
    display: grid;
    place-items: center;
    background: rgba(148, 163, 184, 0.14);
    color: var(--wv-text-2);
    flex: none;
  }
  .flat .ico {
    background: transparent;
    border: 1px solid var(--wv-card-line);
  }
  .more {
    position: absolute;
    right: 0;
    top: 0;
    width: 48px;
    height: 48px;
    display: grid;
    place-items: center;
    color: var(--wv-text-2);
  }
  .more span {
    width: 36px;
    height: 36px;
    border-radius: 18px;
    display: grid;
    place-items: center;
    background: rgba(148, 163, 184, 0.14);
  }
  .name {
    margin-top: auto;
    font-size: 16px;
    font-weight: 500;
    line-height: 20px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .val {
    font-size: 26px;
    font-weight: 600;
    letter-spacing: -0.4px;
    line-height: 28px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .val small {
    font-size: 14px;
    font-weight: 500;
    color: var(--wv-text-2);
    letter-spacing: 0;
  }
  .val.txt {
    font-size: 18px;
    font-weight: 500;
    color: var(--wv-text-2);
    letter-spacing: 0;
  }
  .val.bright {
    color: var(--wv-text);
  }
  .val.pending {
    opacity: 0.6;
  }
  .val.warn {
    font-size: 16px;
    font-weight: 600;
    color: var(--wv-warning);
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .l2.warn {
    color: var(--wv-warning);
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .l2.pending {
    opacity: 0.6;
  }
  .row {
    display: flex;
    align-items: flex-start;
    gap: 8px;
  }
  .l2 {
    font-size: 14px;
    line-height: 18px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .l3 {
    font-size: 13px;
    line-height: 16px;
    color: var(--wv-text-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .hd {
    display: flex;
    gap: 6px;
    align-items: center;
    min-width: 0;
    color: var(--wv-primary-light);
  }
  .hd .name {
    margin-top: 0;
    color: var(--wv-text);
  }
  .btns {
    margin-top: auto;
    display: flex;
    gap: 12px;
  }
  .btns button {
    position: relative;
    overflow: hidden;
    flex: 1;
    height: 44px;
    border-radius: 14px;
    display: grid;
    place-items: center;
    background: rgba(148, 163, 184, 0.14);
    border: 1px solid var(--wv-card-line);
    color: var(--wv-text);
    font: inherit;
    padding: 0;
  }
  .btns button.stop {
    background: var(--wv-text);
    color: var(--wv-surface);
  }
  .warm {
    background: linear-gradient(150deg, rgba(251, 191, 36, 0.3), rgba(251, 191, 36, 0.07) 62%), var(--wv-card);
    border-color: rgba(251, 191, 36, 0.38);
  }
  .warm .ico {
    background: rgba(251, 191, 36, 0.24);
    color: var(--wv-warm);
  }
  .blue {
    background: linear-gradient(150deg, rgba(10, 132, 255, 0.28), rgba(10, 132, 255, 0.06) 62%), var(--wv-card);
    border-color: rgba(10, 132, 255, 0.38);
  }
  .blue .ico {
    background: rgba(10, 132, 255, 0.24);
    color: var(--wv-primary-light);
  }
  .heat {
    background: linear-gradient(150deg, rgba(249, 115, 22, 0.26), rgba(249, 115, 22, 0.05) 62%), var(--wv-card);
    border-color: rgba(249, 115, 22, 0.36);
  }
  .heat .ico {
    background: rgba(249, 115, 22, 0.22);
    color: #fdba74;
  }
  .media {
    background: linear-gradient(150deg, rgba(139, 92, 246, 0.32), rgba(139, 92, 246, 0.06) 62%), var(--wv-card);
    border-color: rgba(139, 92, 246, 0.4);
  }
  .media .ico {
    background: rgba(139, 92, 246, 0.3);
    color: #ddd6fe;
  }
  .ok .ico {
    background: rgba(34, 197, 94, 0.2);
    color: var(--wv-success);
  }
  .unavailable .ico {
    color: #64748b;
  }
  .unavailable .name {
    color: var(--wv-text-2);
  }
`;
