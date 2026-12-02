export interface Activity {
  now: number;
  lastTouch: number;
  pointerDown: boolean;
  overlayOpen: boolean;
  intercomOpen: boolean;
  pendingCommands: number;
  displayOff: boolean;
  waitingSince: number;
}

export const REST_AFTER_MS = 30_000;
export const FORCE_AFTER_MS = 30 * 60_000;

export const atRest = (a: Activity): boolean => {
  if (a.pointerDown || a.intercomOpen) return false;
  if (a.displayOff) return true;
  if (a.now - a.waitingSince >= FORCE_AFTER_MS) return true;
  return !a.overlayOpen && a.pendingCommands === 0 && a.now - a.lastTouch >= REST_AFTER_MS;
};

export interface VersionState {
  builtIn: string;
  atLoad: string | undefined;
  current: string | undefined;
  guard: string | null;
}

export type ReloadReason = "updated" | "stale-bundle";

export const reloadReason = (v: VersionState): ReloadReason | undefined => {
  if (!v.current) return undefined;
  if (v.atLoad && v.current !== v.atLoad) return "updated";
  if (v.atLoad && v.builtIn !== v.atLoad && v.guard !== guardKey(v.builtIn, v.atLoad)) return "stale-bundle";
  return undefined;
};

export const guardKey = (builtIn: string, config: string): string => `${builtIn}->${config}`;

export const READY_HASH = "#wallview-ready";

export const withoutReadyHash = (url: string): string => (url.endsWith(READY_HASH) ? url.slice(0, -READY_HASH.length) : url);
