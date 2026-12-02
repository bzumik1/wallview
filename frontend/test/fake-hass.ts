import type { HassEntity, HomeAssistant } from "../src/hass";

export interface FakeEntity {
  id: string;
  name?: string;
  area?: string;
  device?: string;
  state?: string;
  attributes?: Record<string, unknown>;
  hidden?: boolean;
  category?: "config" | "diagnostic";
  icon?: string;
}

export interface FakeHome {
  areas: [string, string][];
  devices?: { id: string; area?: string; manufacturer?: string }[];
  entities: FakeEntity[];
  language?: string;
}

export const fakeHass = (home: FakeHome): HomeAssistant => {
  const states: Record<string, HassEntity> = {};
  const entities: HomeAssistant["entities"] = {};
  for (const e of home.entities) {
    states[e.id] = {
      entity_id: e.id,
      state: e.state ?? "off",
      attributes: { friendly_name: e.name ?? e.id, ...(e.attributes ?? {}) },
      last_changed: "2026-12-02T00:00:00Z",
      last_updated: "2026-12-02T00:00:00Z",
    };
    entities[e.id] = {
      entity_id: e.id,
      name: e.name ?? null,
      area_id: e.area,
      device_id: e.device,
      hidden: e.hidden,
      entity_category: e.category,
      icon: e.icon,
    };
  }
  return {
    states,
    entities,
    devices: Object.fromEntries(
      (home.devices ?? []).map((d) => [d.id, { id: d.id, area_id: d.area ?? null, manufacturer: d.manufacturer ?? null, model: null, name: d.id, name_by_user: null }]),
    ),
    areas: Object.fromEntries(home.areas.map(([area_id, name]) => [area_id, { area_id, name }])),
    panels: {},
    connected: true,
    language: home.language ?? "en",
    locale: { language: home.language ?? "en" },
    localize: (key: string) => key,
    config: {},
    connection: {
      sendMessagePromise: async () => undefined as never,
      subscribeEvents: async () => () => undefined,
    },
    callService: async () => undefined,
  };
};
