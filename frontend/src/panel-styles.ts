import { css, unsafeCSS } from "lit";
import { background, disabledOpacity, tokens } from "./tokens";

export const panelStyles = unsafeCSS(
  `${tokens.cssText}
${background.cssText}
${css`
  :host {
    display: block;
    position: fixed;
    inset: 0;
    overflow: hidden;
    background: var(--wv-surface);
  }
  .bg {
    position: absolute;
    inset: 0;
  }
  .pager {
    position: absolute;
    inset: 0;
    display: flex;
    overflow-x: auto;
    overflow-y: hidden;
    scroll-snap-type: x mandatory;
    overscroll-behavior: contain;
    overflow-anchor: none;
    scrollbar-width: none;
    touch-action: pan-x;
    will-change: transform;
  }
  .pager::-webkit-scrollbar {
    display: none;
  }
  :host([offline]) .grid {
    opacity: ${disabledOpacity};
    pointer-events: none;
  }
  :host([offline]) .bar {
    visibility: hidden;
  }
  .page {
    position: relative;
    flex: 0 0 100%;
    height: 100%;
    scroll-snap-align: start;
    scroll-snap-stop: always;
    contain: strict;
  }
  .page.message {
    display: grid;
    place-items: center;
    padding: 24px;
    box-sizing: border-box;
    text-align: center;
    color: var(--wv-text-2);
  }
  .bar {
    position: absolute;
    left: 0;
    right: 0;
    top: 8px;
    height: 44px;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    column-gap: 10px;
    padding: 0 14px 0 2px;
    overflow: hidden;
  }
  .bar .title {
    height: 44px;
    padding: 0 8px 0 12px;
    display: flex;
    align-items: center;
    gap: 4px;
    border: 0;
    border-radius: 14px;
    background: none;
    color: var(--wv-text);
    font: inherit;
    font-size: 18px;
    font-weight: 600;
    margin-right: auto;
    max-width: 100%;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .bar .title svg {
    color: var(--wv-text-2);
    flex: none;
  }
  .bar .temp {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 18px;
    font-weight: 600;
    line-height: 44px;
  }
  .bar .temp svg {
    color: var(--wv-primary-light);
  }
  .bar .time {
    font-size: 16px;
    font-weight: 500;
    color: var(--wv-text-2);
    line-height: 44px;
  }
  .grid {
    position: absolute;
    left: 12px;
    right: 12px;
    top: 52px;
    height: 232px;
    display: grid;
    grid-template-columns: 1fr 1fr;
    grid-template-rows: 1fr 1fr;
    gap: 8px;
  }
  .grid.six {
    grid-template-rows: 1fr 1fr 1fr;
  }
  .home {
    position: absolute;
    left: 0;
    right: 0;
    top: 0;
    height: 288px;
  }
  @media (max-aspect-ratio: 5/7) {
    .grid {
      height: auto;
      bottom: 40px;
    }
    .home {
      height: auto;
      bottom: 32px;
    }
    .home > .slot {
      height: 100%;
    }
  }
  .slot {
    min-width: 0;
    min-height: 0;
  }
  .slot[hidden] {
    display: none;
  }
  .zone {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    height: 32px;
  }
  .overlays .ov {
    position: absolute;
    inset: 0;
    display: none;
    background: var(--wv-surface);
  }
  .overlays .ov.open {
    display: block;
    will-change: transform;
    animation: rise 150ms ease-out;
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translateY(12px);
    }
  }
  .dots {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    height: 32px;
    display: flex;
    justify-content: center;
    align-items: center;
    gap: 8px;
    pointer-events: none;
  }
  .dots i {
    width: 8px;
    height: 8px;
    border-radius: 4px;
    background: rgba(var(--wv-neutral-rgb),0.38);
  }
  .dots i.on {
    width: 20px;
    background: var(--wv-primary);
  }
  .dots i.sm {
    width: 5px;
    height: 5px;
  }
  .dots .idx {
    position: absolute;
    right: 16px;
    top: 8px;
    color: var(--wv-text-2);
  }
  .pstrip {
    position: absolute;
    left: 0;
    right: 0;
    top: 0;
    height: 52px;
    box-sizing: border-box;
    display: none;
    align-items: center;
    gap: 10px;
    padding: 8px 16px 0;
    background: linear-gradient(rgba(var(--wv-warning-rgb),0.14), rgba(var(--wv-warning-rgb),0.14)), var(--wv-surface);
    box-shadow: inset 0 -1px 0 rgba(var(--wv-warning-rgb),0.35);
    font-size: 14px;
    font-weight: 500;
    color: var(--wv-warning-pale);
    pointer-events: none;
  }
  :host([offline]) .pstrip {
    display: flex;
  }
`.cssText}`,
);
