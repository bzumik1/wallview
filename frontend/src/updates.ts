import type { HomeAssistant } from "./hass";

export interface Watcher {
  entities(): readonly string[];
  receive(hass: HomeAssistant): void;
}

const GLOBAL_KEYS = ["connected", "localize", "locale", "formatEntityState", "formatEntityAttributeValue", "formatEntityName"] as const;

export const globalsChanged = (previous: HomeAssistant | undefined, next: HomeAssistant): boolean => {
  if (!previous) return true;
  if (GLOBAL_KEYS.some((key) => previous[key] !== next[key])) return true;
  return previous.config?.unit_system !== next.config?.unit_system;
};

export const registriesChanged = (previous: HomeAssistant | undefined, next: HomeAssistant): boolean =>
  !previous || previous.areas !== next.areas || previous.devices !== next.devices || previous.entities !== next.entities;

export class UpdateIndex<T extends Watcher> {
  private byEntity = new Map<string, Set<T>>();
  private watched = new Map<T, readonly string[]>();

  watch(watcher: T): void {
    this.unwatch(watcher);
    const ids = watcher.entities();
    this.watched.set(watcher, ids);
    for (const id of ids) {
      let set = this.byEntity.get(id);
      if (!set) this.byEntity.set(id, (set = new Set()));
      set.add(watcher);
    }
  }

  unwatch(watcher: T): void {
    for (const id of this.watched.get(watcher) ?? []) {
      const set = this.byEntity.get(id);
      set?.delete(watcher);
      if (set && !set.size) this.byEntity.delete(id);
    }
    this.watched.delete(watcher);
  }

  clear(): void {
    this.byEntity.clear();
    this.watched.clear();
  }

  get size(): number {
    return this.watched.size;
  }

  changed(previous: HomeAssistant | undefined, next: HomeAssistant): Set<T> {
    if (!previous || globalsChanged(previous, next)) return new Set(this.watched.keys());
    const result = new Set<T>();
    for (const [id, watchers] of this.byEntity) {
      if (previous.states[id] === next.states[id] && previous.entities[id] === next.entities[id]) continue;
      for (const watcher of watchers) result.add(watcher);
    }
    return result;
  }
}

export class FormatCache {
  private cache = new WeakMap<object, string>();
  private attributes = new WeakMap<object, Map<string, string>>();
  private formatter: unknown;

  state(hass: HomeAssistant, entityId: string): string {
    const stateObj = hass.states[entityId];
    if (!stateObj) return "";
    if (this.formatter !== hass.formatEntityState) {
      this.formatter = hass.formatEntityState;
      this.cache = new WeakMap();
      this.attributes = new WeakMap();
    }
    let text = this.cache.get(stateObj);
    if (text === undefined) {
      text = hass.formatEntityState ? hass.formatEntityState(stateObj) : stateObj.state;
      this.cache.set(stateObj, text);
    }
    return text;
  }

  attribute(hass: HomeAssistant, entityId: string, attribute: string): string | undefined {
    const stateObj = hass.states[entityId];
    if (!stateObj || !hass.formatEntityAttributeValue) return undefined;
    if (this.formatter !== hass.formatEntityState) this.state(hass, entityId);
    let map = this.attributes.get(stateObj);
    if (!map) this.attributes.set(stateObj, (map = new Map()));
    let text = map.get(attribute);
    if (text === undefined) map.set(attribute, (text = hass.formatEntityAttributeValue(stateObj, attribute)));
    return text;
  }
}
