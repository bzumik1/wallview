export interface HassEntity {
  entity_id: string;
  state: string;
  attributes: Record<string, unknown> & {
    friendly_name?: string;
    device_class?: string;
    icon?: string;
    unit_of_measurement?: string;
    entity_id?: string[];
  };
  last_changed: string;
  last_updated: string;
  context?: { id: string };
}

export interface EntityRegistryDisplayEntry {
  entity_id: string;
  name?: string | null;
  icon?: string;
  device_id?: string;
  area_id?: string;
  labels?: string[];
  hidden?: boolean;
  entity_category?: "config" | "diagnostic";
  platform?: string;
  display_precision?: number;
}

export interface DeviceRegistryEntry {
  id: string;
  area_id: string | null;
  manufacturer: string | null;
  model: string | null;
  name: string | null;
  name_by_user: string | null;
}

export interface AreaRegistryEntry {
  area_id: string;
  name: string;
  icon?: string | null;
  floor_id?: string | null;
}

export interface PanelInfo {
  component_name: string;
  url_path: string;
  config?: Record<string, unknown> | null;
}

export interface HassLocale {
  language: string;
  number_format?: string;
  time_format?: string;
  time_zone?: string;
}

export interface HassConnection {
  sendMessagePromise<T>(message: Record<string, unknown>): Promise<T>;
  subscribeEvents(callback: (event: unknown) => void, eventType: string): Promise<() => void>;
}

export interface HomeAssistant {
  states: Record<string, HassEntity>;
  entities: Record<string, EntityRegistryDisplayEntry>;
  devices: Record<string, DeviceRegistryEntry>;
  areas: Record<string, AreaRegistryEntry>;
  panels: Record<string, PanelInfo>;
  connected: boolean;
  language: string;
  locale: HassLocale;
  localize: (key: string, ...args: unknown[]) => string;
  config: { unit_system?: Record<string, string>; time_zone?: string };
  user?: { id: string; is_admin: boolean; name: string };
  connection: HassConnection;
  callService(domain: string, service: string, data?: Record<string, unknown>, target?: Record<string, unknown>): Promise<unknown>;
  formatEntityState?(stateObj: HassEntity, state?: string): string;
  formatEntityAttributeValue?(stateObj: HassEntity, attribute: string, value?: unknown): string;
  formatEntityName?(stateObj: HassEntity, type: { type: string }): string;
}

export const domainOf = (entityId: string): string => entityId.slice(0, entityId.indexOf("."));

const DOOR_CLASSES = new Set(["garage", "gate", "door"]);

export const isDoorCover = (stateObj: HassEntity | undefined): boolean =>
  !!stateObj && domainOf(stateObj.entity_id) === "cover" && DOOR_CLASSES.has(String(stateObj.attributes.device_class ?? ""));
