import { domainOf, type HomeAssistant } from "./hass";
import { t } from "./i18n";
import { isStrip } from "./names";
import { isTall } from "./tokens";

export interface HomeOptions {
  weather?: string;
  temperature?: string;
  humidity?: string;
  scenes?: string[];
  mode?: string;
}

export interface StrategyConfig {
  type?: string;
  panel?: string;
  hidden_areas?: string[];
  area_order?: string[];
  tiles_per_page?: 4 | 6;
  home?: HomeOptions;
  rest_page?: "home" | "panel";
  return_home_after?: number;
  allow_locks?: boolean;
  allow_more_info?: boolean;
  hold_scenes?: string[];
}

export interface CardConfig {
  type: string;
  [key: string]: unknown;
}

export interface ViewConfig {
  type: string;
  path: string;
  title: string;
  area?: string;
  temperature?: string;
  humidity?: string;
  tiles?: number;
  cards: CardConfig[];
}

export interface PanelSettings {
  panel?: string;
  panel_area?: string;
  rest_page: "home" | "panel";
  return_home_after: number;
  hold_scenes: string[];
}

export interface DashboardConfig {
  title: string;
  views: ViewConfig[];
  wallview: PanelSettings;
}

const VIEW = "custom:wallview-view";
const TILE = "custom:wallview-tile";
const GROUP = "custom:wallview-group";
const HOME = "custom:wallview-home";
const WALLVIEW_MANUFACTURER = "WallView";
const DOOR_COVERS = new Set(["garage", "gate", "door"]);
const ORDER = ["light", "cover", "climate", "media_player", "fan", "switch", "valve", "vacuum", "lock", "scene", "script"];
const NEEDS_MORE_INFO = new Set(["vacuum", "valve"]);
const DEFAULT_RETURN = 120;

interface Thing {
  entity: string;
  domain: string;
}

const deviceArea = (hass: HomeAssistant, deviceId: string | undefined): string | undefined =>
  deviceId ? hass.devices[deviceId]?.area_id ?? undefined : undefined;

export const entityArea = (hass: HomeAssistant, entityId: string): string | undefined => {
  const entry = hass.entities[entityId];
  return entry?.area_id ?? deviceArea(hass, entry?.device_id);
};

const isPanelDevice = (hass: HomeAssistant, deviceId: string | undefined): boolean =>
  !!deviceId && hass.devices[deviceId]?.manufacturer === WALLVIEW_MANUFACTURER;

export const shown = (hass: HomeAssistant, entityId: string): boolean => {
  const entry = hass.entities[entityId];
  if (!entry || entry.hidden || entry.entity_category) return false;
  if (isPanelDevice(hass, entry.device_id)) return false;
  return entityId in hass.states;
};

const allowed = (domain: string, config: StrategyConfig): boolean => {
  if (domain === "lock") return !!config.allow_locks;
  if (NEEDS_MORE_INFO.has(domain)) return !!config.allow_more_info;
  return ORDER.includes(domain);
};

interface AreaBucket {
  things: Thing[];
  temperature?: string;
  humidity?: string;
}

const bucketize = (hass: HomeAssistant, config: StrategyConfig): Map<string, AreaBucket> => {
  const buckets = new Map<string, AreaBucket>();
  for (const id of Object.keys(hass.entities)) {
    if (!shown(hass, id)) continue;
    const area = entityArea(hass, id);
    if (!area) continue;
    let bucket = buckets.get(area);
    if (!bucket) buckets.set(area, (bucket = { things: [] }));
    const domain = domainOf(id);
    if (domain === "sensor") {
      const deviceClass = hass.states[id].attributes.device_class;
      if (deviceClass === "temperature") bucket.temperature ??= id;
      if (deviceClass === "humidity") bucket.humidity ??= id;
    } else if (allowed(domain, config)) bucket.things.push({ entity: id, domain });
  }
  for (const bucket of buckets.values()) bucket.things.sort((a, b) => ORDER.indexOf(a.domain) - ORDER.indexOf(b.domain));
  return buckets;
};

const tile = (thing: Thing): CardConfig => ({ type: TILE, entity: thing.entity });

const isDoorCover = (hass: HomeAssistant, thing: Thing): boolean =>
  thing.domain === "cover" && DOOR_COVERS.has(String(hass.states[thing.entity]?.attributes.device_class ?? ""));

const fit = (hass: HomeAssistant, all: Thing[], perPage: number): CardConfig[] => {
  if (all.length <= perPage) return all.map(tile);
  const first = all.find((thing) => thing.domain === "light" && !isStrip(hass, thing.entity));
  const things = first ? [first, ...all.filter((thing) => thing !== first)] : all;
  const lights = things.filter((thing) => thing.domain === "light");
  const blinds = things.filter((thing) => thing.domain === "cover" && !isDoorCover(hass, thing));
  const cards: CardConfig[] = [];
  let lightsGrouped = false;
  let blindsGrouped = false;
  let count = things.length;
  const main = lights[0];
  const others = lights.filter((thing) => thing !== main);
  if (others.length > 1) {
    lightsGrouped = true;
    count -= others.length - 1;
  }
  if (count > perPage && blinds.length > 1) {
    blindsGrouped = true;
    count -= blinds.length - 1;
  }
  for (const thing of things) {
    if (lightsGrouped && others.includes(thing)) {
      if (thing === others[0]) cards.push({ type: GROUP, kind: "other_lights", entities: others.map((o) => o.entity) });
      continue;
    }
    if (blindsGrouped && blinds.includes(thing)) {
      if (thing === blinds[0]) cards.push({ type: GROUP, kind: "blinds", entities: blinds.map((b) => b.entity) });
      continue;
    }
    cards.push(tile(thing));
  }
  return cards;
};

const orderedAreas = (hass: HomeAssistant, config: StrategyConfig, panelArea: string | undefined): string[] => {
  const hidden = new Set(config.hidden_areas ?? []);
  const known = Object.keys(hass.areas);
  const preferred = (config.area_order ?? []).filter((id) => known.includes(id));
  const rest = known.filter((id) => !preferred.includes(id));
  const order = [...preferred, ...rest].filter((id) => !hidden.has(id));
  if (panelArea && order.includes(panelArea)) return [panelArea, ...order.filter((id) => id !== panelArea)];
  return order;
};

const homeCard = (hass: HomeAssistant, config: StrategyConfig, panelBucket: AreaBucket | undefined): CardConfig => {
  const home = config.home ?? {};
  const weather = home.weather ?? Object.keys(hass.states).find((id) => domainOf(id) === "weather");
  const temperature = home.temperature ?? panelBucket?.temperature;
  const humidity = home.humidity ?? panelBucket?.humidity;
  const scenes = home.scenes ?? Object.keys(hass.states).filter((id) => domainOf(id) === "scene" && shown(hass, id) && !entityArea(hass, id)).slice(0, 4);
  const card: CardConfig = { type: HOME, scenes };
  if (weather) card.weather = weather;
  if (temperature) card.temperature = temperature;
  if (humidity) card.humidity = humidity;
  if (home.mode) card.mode = home.mode;
  if (config.hold_scenes?.length) card.hold_scenes = config.hold_scenes;
  return card;
};

export const generateDashboard = (config: StrategyConfig, hass: HomeAssistant): DashboardConfig => {
  const perPage = config.tiles_per_page === 6 ? 6 : config.tiles_per_page === 4 ? 4 : isTall() ? 6 : 4;
  const panelArea = config.panel ? deviceArea(hass, config.panel) : undefined;
  const buckets = bucketize(hass, config);
  const home = homeCard(hass, config, panelArea ? buckets.get(panelArea) : undefined);
  const lightAreas: Record<string, string> = {};
  home.light_areas = lightAreas;
  const views: ViewConfig[] = [{ type: VIEW, path: "home", title: t(hass.locale?.language, "home"), cards: [home] }];
  for (const areaId of orderedAreas(hass, config, panelArea)) {
    const bucket = buckets.get(areaId);
    if (!bucket?.things.length) continue;
    for (const { domain, entity } of bucket.things) if (domain === "light") lightAreas[entity] = areaId;
    const cards = fit(hass, bucket.things, perPage);
    const { temperature, humidity } = bucket;
    const base = areaId === "home" ? "area-home" : areaId;
    for (let page = 0; page * perPage < cards.length; page++) {
      const view: ViewConfig = {
        type: VIEW,
        path: page ? `${base}-${page + 1}` : base,
        title: hass.areas[areaId].name,
        area: areaId,
        cards: cards.slice(page * perPage, (page + 1) * perPage),
      };
      if (temperature) view.temperature = temperature;
      if (humidity) view.humidity = humidity;
      if (perPage === 6) view.tiles = 6;
      views.push(view);
    }
  }
  const settings: PanelSettings = {
    rest_page: config.rest_page === "panel" && panelArea ? "panel" : "home",
    return_home_after: config.return_home_after ?? DEFAULT_RETURN,
    hold_scenes: config.hold_scenes ?? [],
  };
  if (config.panel) settings.panel = config.panel;
  if (panelArea) settings.panel_area = panelArea;
  return { title: "WallView", views, wallview: settings };
};
