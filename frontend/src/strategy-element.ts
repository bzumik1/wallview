import type { HomeAssistant } from "./hass";
import { generateDashboard, type StrategyConfig } from "./strategy";

export class WallViewStrategy extends HTMLElement {
  static async generate(config: StrategyConfig, hass: HomeAssistant) {
    return generateDashboard(config, hass);
  }
}
