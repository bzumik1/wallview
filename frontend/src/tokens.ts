import { css, unsafeCSS } from "lit";
import { SCENE_HOLD_MS } from "./press";
import { background as backdrop, color, font, screen, state } from "../../docs/design/tokens.json";

export const disabledOpacity = state.disabled.opacity;

const channels = (hex: string): string | undefined => {
  const match = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(hex);
  return match ? match.slice(1).map((pair) => parseInt(pair, 16)).join(",") : undefined;
};

const withAlpha = (hex: string, alpha: number): string => {
  const rgb = channels(hex);
  if (!rgb) throw new Error(`tokens.json: ${hex} is not a six-digit hex colour`);
  return `rgba(${rgb},${alpha})`;
};

const vars = [
  ...Object.entries(color).map(([name, value]) => `--wv-${name}:${value};`),
  ...Object.entries(color).flatMap(([name, value]) => {
    const rgb = channels(value);
    return rgb ? [`--wv-${name}-rgb:${rgb};`] : [];
  }),
  `--wv-pressed:${withAlpha(state.pressed.overlay, state.pressed["dashboard-alpha"])};`,
].join("");

const glows = backdrop.glows.map(
  (glow) =>
    `radial-gradient(${glow.rx * screen.width}px ${glow.ry * screen.height}px at ${glow.x * 100}% ${glow.y * 100}%, ${withAlpha(glow.color, glow.alpha)}, ${withAlpha(glow.color, 0)} ${glow["fade-at"] * 100}%)`,
);
const base = `linear-gradient(180deg, ${backdrop.base.map((stop, index) => `${stop} ${backdrop["base-stops"][index] * 100}%`).join(", ")})`;

export const tokens = css`
  :host {
    ${unsafeCSS(vars)}
    --wv-font: "WallView Inter", "${unsafeCSS(font.family)}", system-ui, sans-serif;
    font-family: var(--wv-font);
    font-variant-numeric: tabular-nums;
    color: var(--wv-text);
    -webkit-font-smoothing: antialiased;
    -webkit-tap-highlight-color: transparent;
    user-select: none;
    -webkit-user-select: none;
    -webkit-touch-callout: none;
  }
  [disabled] {
    opacity: ${disabledOpacity};
  }
`;

export const background = css`
  .wv-bg {
    background: ${unsafeCSS([...glows, base].join(", "))};
  }
`;

export const TALL_QUERY = "(max-aspect-ratio: 5/7)";

export const isTall = (): boolean => typeof window !== "undefined" && !!window.matchMedia?.(TALL_QUERY).matches;

export const holdBar = css`
  .hbar{position:absolute;left:0;bottom:0;height:4px;width:100%;background:var(--wv-primary);transform-origin:0 0;transform:scaleX(0)}
  [data-holding] .hbar{animation:hbar ${SCENE_HOLD_MS}ms linear forwards;will-change:transform}
  @keyframes hbar{to{transform:scaleX(1)}}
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
    background: var(--wv-pressed);
    pointer-events: none;
  }
  .more[data-pressed]::after {
    display: none;
  }
  .more[data-pressed] span {
    background: rgba(var(--wv-neutral-rgb),0.3);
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
    background: rgba(var(--wv-neutral-rgb),0.14);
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
    background: rgba(var(--wv-neutral-rgb),0.14);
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
  .tile > .name {
    margin-right: -4px;
  }
  @media (max-aspect-ratio: 5/7) {
    .tile:not(.compact) .name {
      white-space: normal;
      display: -webkit-box;
      -webkit-line-clamp: 2;
      -webkit-box-orient: vertical;
    }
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
  .l2.pending,
  .l3.pending {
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
    background: rgba(var(--wv-neutral-rgb),0.14);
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
    background: linear-gradient(150deg, rgba(var(--wv-warm-rgb),0.3), rgba(var(--wv-warm-rgb),0.07) 62%), var(--wv-card);
    border-color: rgba(var(--wv-warm-rgb),0.38);
  }
  .warm .ico {
    background: rgba(var(--wv-warm-rgb),0.24);
    color: var(--wv-warm);
  }
  .blue {
    background: linear-gradient(150deg, rgba(var(--wv-primary-rgb),0.28), rgba(var(--wv-primary-rgb),0.06) 62%), var(--wv-card);
    border-color: rgba(var(--wv-primary-rgb),0.38);
  }
  .blue .ico {
    background: rgba(var(--wv-primary-rgb),0.24);
    color: var(--wv-primary-light);
  }
  .heat {
    background: linear-gradient(150deg, rgba(var(--wv-heat-rgb),0.26), rgba(var(--wv-heat-rgb),0.05) 62%), var(--wv-card);
    border-color: rgba(var(--wv-heat-rgb),0.36);
  }
  .heat .ico {
    background: rgba(var(--wv-heat-rgb),0.22);
    color: var(--wv-heat-pale);
  }
  .media {
    background: linear-gradient(150deg, rgba(var(--wv-media-rgb),0.32), rgba(var(--wv-media-rgb),0.06) 62%), var(--wv-card);
    border-color: rgba(var(--wv-media-rgb),0.4);
  }
  .media .ico {
    background: rgba(var(--wv-media-rgb),0.3);
    color: var(--wv-media-pale);
  }
  .ok .ico {
    background: rgba(var(--wv-success-rgb),0.2);
    color: var(--wv-success);
  }
  .unavailable .ico {
    color: var(--wv-text-3);
  }
  .unavailable .name {
    color: var(--wv-text-2);
  }
  :host([offline]) :is([disabled], .pending) {
    opacity: 1;
  }
`;
