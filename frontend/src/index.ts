import { WallViewGroup } from "./cards/group";
import { WallViewHome } from "./cards/home";
import { WallViewTile } from "./cards/tile";
import { WallViewUnsupported } from "./cards/unsupported";
import { registerFont } from "./font";
import { WallViewPanelShell } from "./panel-shell";
import { WallViewStrategy } from "./strategy-element";
import { VERSION } from "./version";
import { WallViewView } from "./view";

const define = (tag: string, element: CustomElementConstructor): void => {
  if (!customElements.get(tag)) customElements.define(tag, element);
};

define("wallview-tile", WallViewTile);
define("wallview-group", WallViewGroup);
define("wallview-home", WallViewHome);
define("wallview-unsupported", WallViewUnsupported);
define("wallview-view", WallViewView);
define("wallview-panel", WallViewPanelShell);
define("ll-strategy-dashboard-wallview", WallViewStrategy);

interface Registry {
  customCards?: { type: string; name: string; description: string; preview?: boolean }[];
  customStrategies?: { type: string; strategyType: string; name: string; description: string }[];
}

const registry = window as unknown as Registry;
registry.customCards ??= [];
for (const card of [
  { type: "wallview-tile", name: "WallView tile", description: "A tile for one entity, sized for the WallView panel" },
  { type: "wallview-group", name: "WallView group", description: "Several lights or blinds as one tile" },
  { type: "wallview-home", name: "WallView home", description: "Clock, home values, status and scenes" },
]) {
  if (!registry.customCards.some((c) => c.type === card.type)) registry.customCards.push(card);
}
registry.customStrategies ??= [];
if (!registry.customStrategies.some((s) => s.type === "wallview")) {
  registry.customStrategies.push({ type: "wallview", strategyType: "dashboard", name: "WallView", description: `Pages for the WallView panel, built from areas (${VERSION})` });
}

registerFont(import.meta.url);
