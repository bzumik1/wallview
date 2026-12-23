import { html, render } from "lit";
import type { HassEntity, HomeAssistant } from "./hass";
import { languageOf, t } from "./i18n";
import { areaOf, inScope } from "./scope";

export interface Doorbell {
  camera: string;
  ring?: string;
  event_type?: string;
  lock?: string;
  hidden: string[];
  panel?: boolean;
}

export function doorbell(strategy?: Record<string, unknown>): Doorbell | undefined {
  const d = strategy?.doorbell as Record<string, unknown> | undefined;
  if (typeof d?.camera !== "string" || !/^camera\.[a-z0-9_]+$/.test(d.camera)) return;
  return {
    camera: d.camera,
    ring: typeof d.ring === "string" && /^(event|binary_sensor)\.[a-z0-9_]+$/.test(d.ring) ? d.ring : undefined,
    event_type: typeof d.event_type === "string" ? d.event_type : undefined,
    lock: strategy?.allow_locks === true && typeof d.lock === "string" && /^lock\.[a-z0-9_]+$/.test(d.lock) ? d.lock : undefined,
    panel: !!strategy?.panel || !!new URLSearchParams(location.search).get("panel"),
    hidden: Array.isArray(strategy?.hidden_areas) ? [...strategy.hidden_areas] : [],
  };
}

export function rang(d: Doorbell, before: HomeAssistant, now: HomeAssistant, since: number): boolean {
  if (!d.ring || !before.connected || !now.connected || before.connection !== now.connection) return false;
  const old = before.states[d.ring];
  const next = now.states[d.ring];
  if (!old || !next || old.state === next.state) return false;
  const event = d.ring.startsWith("event.");
  if (event) {
    if (d.event_type !== undefined && next.attributes.event_type !== d.event_type) return false;
    if (old.state !== "unknown" && !(Date.parse(old.state) < Date.parse(next.state))) return false;
  } else if (old.state !== "off" || next.state !== "on") return false;
  const time = Date.parse(event ? next.state : next.last_changed);
  const age = Date.now() - time;
  return time >= since && age >= -2000 && age < 15000;
}

interface CameraStream extends HTMLElement {
  stateObj: HassEntity;
  hass: HomeAssistant;
  muted: boolean;
  fitMode: string;
  videoElement?: HTMLVideoElement;
  microphoneTrack?: MediaStreamTrack;
  toggleMicrophone?(): Promise<void>;
}

interface StreamStatus {
  type?: string;
  connecting: boolean;
  hasAudio: boolean;
  disconnected?: string;
  unavailable?: boolean;
}

const mediaLoss = ["pause", "ended", "waiting", "stalled", "seeking", "emptied", "error", "abort"];
const frameTimeout = 350;

const words = {
  en: ["Talk", "Listen", "Stop", "Mute", "Hold 1 s", "Unlocked", "Camera unavailable", "Talk unavailable", "Audio failed", "Snapshot", "Lock unavailable", "Audio unavailable", "Locked"],
  cs: ["Mluvit", "Poslech", "Ukončit", "Ztlumit", "Držet 1 s", "Odemčeno", "Kamera nedostupná", "Mluvení nedostupné", "Chyba zvuku", "Snímek", "Zámek nedostupný", "Zvuk nedostupný", "Zamčeno"],
  fr: ["Parler", "Écouter", "Arrêter", "Couper", "Tenir 1 s", "Déverrouillé", "Caméra indisponible", "Micro indisponible", "Échec audio", "Photo", "Serrure indisponible", "Audio indisponible", "Verrouillé"],
  es: ["Hablar", "Escuchar", "Terminar", "Silenciar", "Mantén 1 s", "Desbloqueado", "Cámara no disponible", "Hablar no disponible", "Fallo de audio", "Foto", "Cerradura no disponible", "Audio no disponible", "Bloqueado"],
};

const styles = `
dialog.intercom{position:fixed;inset:0;margin:0;padding:0;border:0;width:100%;height:100%;max-width:none;max-height:none;background:var(--wv-surface);color:var(--wv-text);font:600 14px var(--wv-font);touch-action:none;overflow:hidden}
dialog.intercom[open]{display:grid;grid-template-rows:44px minmax(0,1fr) 32px auto}
dialog.intercom header,dialog.intercom footer{display:flex;align-items:center;gap:6px;padding:0 10px}
dialog.intercom header span{flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
dialog.intercom button{color:inherit;background:var(--wv-elevated);border:none;border-radius:14px;font:inherit;position:relative;overflow:hidden;height:44px;min-width:44px;touch-action:none}
dialog.intercom footer{align-items:flex-start;height:68px}
dialog.intercom [hidden]{display:none}
dialog.intercom footer button{height:52px;flex:1;padding:2px}
dialog.intercom button:disabled{opacity:.45}
dialog.intercom button[aria-pressed=true]{background:var(--wv-success);color:var(--wv-surface)}
dialog.intercom button:enabled:active{background:var(--wv-muted-fill);color:var(--wv-text)}
dialog.intercom small{display:block;font-size:11px}
dialog.intercom section{display:grid;place-items:center;overflow:hidden;background:var(--wv-surface);pointer-events:none}
dialog.intercom ha-camera-stream,dialog.intercom img{width:100%;height:100%;object-fit:contain;min-height:0}
dialog.intercom output{align-self:center;text-align:center;color:var(--wv-warning-pale);font-size:13px}
dialog.intercom i{position:absolute;inset:auto 0 0;height:5px;background:var(--wv-warning-pale);transform:scaleX(0);transform-origin:left}
dialog.intercom .holding i{transition:transform 1s linear;transform:scaleX(1)}
dialog.intercom .pending i{transform:scaleX(1)}
`;

export class Intercom {
  readonly dialog = document.createElement("dialog");
  private stream?: CameraStream;
  private status?: StreamStatus;
  private input = false;
  private output = false;
  private routes = 0;
  private checkingRoutes = false;
  private permission?: PermissionStatus;
  private devices?: MediaDevices;
  private supportsTalk = false;
  private microphone = "off";
  private audioFailed = false;
  private fallback = false;
  private picture?: string;
  private revoked = false;
  private micRequest = 0;
  private listenRequest = 0;
  private armed = false;
  private active = false;
  private available?: boolean;
  private loading = 0;
  private arm = 0;
  private monitor = 0;
  private video?: HTMLVideoElement;
  private frames = 0;
  private lastFrame = 0;
  private started = 0;
  private live = false;
  private holdUntil = 0;
  private pending = 0;
  private failure = 0;
  private down?: { pointerId: number; clientX: number; clientY: number; button: HTMLButtonElement; player?: CameraStream; talking: boolean; muted?: boolean };
  private session = 0;

  constructor(private config: Doorbell, private hass: HomeAssistant, private close: () => void) {
    this.dialog.className = "intercom";
    this.dialog.addEventListener("cancel", e => { e.preventDefault(); this.close(); });
    this.dialog.addEventListener("pointerdown", this.start);
    this.dialog.addEventListener("pointermove", this.move);
    this.dialog.addEventListener("pointerup", this.end);
    this.dialog.addEventListener("pointercancel", this.cancel);
    this.dialog.addEventListener("pointerleave", this.cancel);
    this.dialog.addEventListener("lostpointercapture", this.cancel);
    window.addEventListener("blur", this.cancel);
  }

  update(hass: HomeAssistant, visible: boolean): void {
    const previous = this.hass;
    if (!hass.connected || previous.connection !== hass.connection) this.revoke();
    this.hass = hass;
    const active = visible && hass.connected;
    const camera = hass.states[this.config.camera];
    const available = camera?.entity_id === this.config.camera && !["unknown", "unavailable"].includes(camera.state);
    if (active !== this.active || available !== this.available || previous.connection !== hass.connection) {
      this.stop();
      this.active = active;
      this.available = available;
      const session = this.session;
      requestAnimationFrame(() => {
        if (session === this.session) this.arm = window.setTimeout(() => { this.armed = true; this.draw(); }, 600);
      });
      if (active && available) this.load(session);
    }
    if (this.stream) {
      this.stream.hass = hass;
      this.stream.stateObj = camera;
    }
    if (!this.canUnlock && this.holdUntil) this.cancel();
    if (this.pending && this.lock?.state === "unlocked") {
      window.clearTimeout(this.pending);
      this.pending = 0;
    }
    this.draw();
  }

  private revoke(): void {
    this.revoked = true;
    this.cancel();
    window.clearTimeout(this.pending);
    window.clearTimeout(this.failure);
    this.pending = this.failure = 0;
  }

  disableUnlock(): void {
    this.revoke();
    this.config = { ...this.config, lock: undefined };
    if (this.stream) {
      this.release();
      this.status = undefined;
      this.audioFailed = false;
      window.clearTimeout(this.loading);
      this.load(this.session);
    }
    this.draw();
  }

  destroy(): void {
    window.removeEventListener("blur", this.cancel);
    this.revoke();
    this.stop();
    this.dialog.close();
    this.dialog.remove();
  }

  private stop(): void {
    this.session++;
    window.clearTimeout(this.arm);
    window.clearTimeout(this.loading);
    this.armed = this.fallback = this.audioFailed = false;
    this.picture = undefined;
    this.status = undefined;
    this.release();
  }

  private release(): void {
    this.routes++;
    this.devices?.removeEventListener?.("devicechange", this.checkRoutes);
    this.permission?.removeEventListener("change", this.permissionChanged);
    this.devices = this.permission = undefined;
    this.checkingRoutes = this.input = this.output = false;
    this.stopMonitor();
    this.cancel();
    this.micRequest++;
    this.listenRequest++;
    this.microphone = "off";
    this.supportsTalk = false;
    const player = this.stream;
    this.stream = undefined;
    player?.microphoneTrack?.stop();
    player?.remove();
  }

  private snapshot(session: number): void {
    if (session !== this.session || this.fallback) return;
    window.clearTimeout(this.loading);
    this.loading = 0;
    this.release();
    this.fallback = true;
    const url = this.hass.states[this.config.camera]?.attributes.entity_picture;
    if (typeof url === "string" && url.startsWith("/api/camera_proxy/")) this.picture = url;
    this.draw();
  }

  private permissionChanged = (): void => {
    if (this.permission?.state === "denied" && this.talking) this.stream?.microphoneTrack?.stop();
    this.draw();
  };

  private checkRoutes = async (): Promise<void> => {
    const player = this.stream;
    if (!player || this.revoked || this.config.panel) return;
    const request = ++this.routes;
    this.checkingRoutes = true;
    this.draw();
    let list: MediaDeviceInfo[] = [];
    try {
      list = await this.devices?.enumerateDevices?.() ?? [];
    } catch {
      list = [];
    }
    if (request !== this.routes) return;
    this.output = list.some(d => d.kind === "audiooutput");
    if (!this.output) {
      this.listenRequest++;
      player.muted = true;
      const video = this.media;
      if (video) video.muted = true;
    }
    let input = list.some(d => d.kind === "audioinput");
    if (input && navigator.permissions?.query && !this.permission) {
      try {
        const permission = await navigator.permissions.query({ name: "microphone" as PermissionName });
        if (request !== this.routes) return;
        permission.addEventListener("change", this.permissionChanged);
        this.permission = permission;
      } catch {
        input = false;
      }
    }
    if (request !== this.routes) return;
    this.checkingRoutes = false;
    this.input = input;
    if (!this.input && this.talking) player.microphoneTrack?.stop();
    this.draw();
  };

  private async load(session: number): Promise<void> {
    if (typeof HTMLVideoElement !== "function" || typeof HTMLVideoElement.prototype.play !== "function") return this.snapshot(session);
    const tag = "ha-camera-stream";
    const deadline = () => window.setTimeout(() => this.snapshot(session), 12000);
    this.loading = deadline();
    try {
      if (!customElements.get(tag)) {
        const helpers = await (window as unknown as { loadCardHelpers(): Promise<{ importMoreInfoControl(type: string): void }> }).loadCardHelpers();
        if (session !== this.session || this.fallback) return;
        helpers.importMoreInfoControl("camera");
        await customElements.whenDefined(tag);
      }
      if (session !== this.session || this.fallback) return;
      const player = this.stream = document.createElement(tag) as CameraStream;
      player.muted = true;
      player.fitMode = "contain";
      player.hass = this.hass;
      player.stateObj = this.hass.states[this.config.camera];
      const listen = <T>(name: string, handler: (detail: T) => void) =>
        player.addEventListener(name, e => {
          if (this.stream !== player) return;
          handler((e as CustomEvent<T>).detail);
          this.draw();
        });
      listen<{ capabilities?: { two_way_audio?: boolean } }>("camera-capabilities-changed", d => { this.supportsTalk = d.capabilities?.two_way_audio === true; });
      listen<StreamStatus>("camera-stream-status-changed", d => {
        if (d.disconnected || d.unavailable) return this.snapshot(session);
        if (this.status?.type !== d.type || d.connecting !== false) this.stopMonitor();
        this.status = d;
        if (this.playing) {
          if (!this.monitor && this.config.lock && !this.revoked && d.type !== "mjpeg") this.sample();
          window.clearTimeout(this.loading);
          this.loading = 0;
        } else {
          if (this.holdUntil) this.cancel();
          if (!this.loading) this.loading = deadline();
        }
      });
      listen<{ state: string }>("microphone-changed", d => {
        this.microphone = d.state;
        this.audioFailed = d.state === "denied";
        if (d.state === "on" && (!this.input || this.permission?.state === "denied")) player.microphoneTrack?.stop();
      });
      if (!this.config.panel && !this.revoked) {
        this.devices = navigator.mediaDevices;
        this.devices?.addEventListener?.("devicechange", this.checkRoutes);
        void this.checkRoutes();
      }
      this.draw();
    } catch {
      this.snapshot(session);
    }
  }

  private get lock() {
    const id = this.config.lock;
    if (!id || !inScope(this.hass, id)) return;
    const state = this.hass.states[id];
    const area = areaOf(this.hass, id);
    if (!area || this.hass.areas[area]?.area_id !== area || this.config.hidden.includes(area) || state.attributes.code_format) return;
    return state;
  }

  private get playing() {
    return !!this.stream?.isConnected && this.status?.connecting === false &&
      ["web_rtc", "hls", "mjpeg"].includes(this.status.type ?? "");
  }

  private get media() {
    try {
      const video = this.stream?.videoElement;
      return video instanceof EventTarget ? video : undefined;
    } catch {
      return undefined;
    }
  }

  private get playable() {
    const video = this.video;
    return video && video === this.media && video.isConnected && video.paused === false &&
      video.ended === false && !video.seeking && !video.error && video.readyState >= 2 && video.playbackRate > 0;
  }

  private lost = (): void => {
    this.frames = -1;
    this.live = false;
    if (this.holdUntil) this.cancel();
    this.draw();
  };

  private stopMonitor(): void {
    window.clearTimeout(this.monitor);
    this.monitor = 0;
    for (const event of mediaLoss) this.video?.removeEventListener(event, this.lost);
    this.video = undefined;
    this.live = false;
    if (this.holdUntil) this.cancel();
  }

  private sample = (): void => {
    const video = this.media;
    const wasLive = this.live;
    if (this.video !== video) {
      this.stopMonitor();
      this.video = video;
      for (const event of mediaLoss) video?.addEventListener(event, this.lost);
      this.frames = -1;
    }
    const now = performance.now();
    let frames = -1;
    try {
      if (video?.getVideoPlaybackQuality && this.playable) {
        const { totalVideoFrames, droppedVideoFrames } = video.getVideoPlaybackQuality();
        const count = totalVideoFrames - droppedVideoFrames;
        if (Number.isFinite(count) && count >= 0) frames = count;
      }
    } catch {
      frames = -1;
    }
    if (frames < 0 || this.frames < 0 || frames < this.frames || now - this.lastFrame >= frameTimeout) {
      this.live = false;
      this.started = this.lastFrame = now;
      if (this.holdUntil) this.cancel();
    } else if (frames > this.frames) {
      this.lastFrame = now;
      this.live = now - this.started >= 600;
    }
    this.frames = frames;
    if (wasLive !== this.live) this.draw();
    if (this.holdUntil) {
      if (!this.canUnlock || this.down?.player !== this.stream) this.cancel();
      else if (this.lastFrame >= this.holdUntil) {
        this.cancel();
        this.unlock();
      }
    }
    const remaining = this.holdUntil - now;
    this.monitor = window.setTimeout(this.sample, remaining > 0 ? Math.min(100, remaining) : 100);
  };

  private get canUnlock() {
    return !this.revoked && this.playing && this.live && this.playable && performance.now() - this.lastFrame < frameTimeout &&
      this.active && this.armed && !this.pending && this.lock?.state === "locked";
  }

  private get talking() {
    return this.microphone === "on" || this.microphone === "connecting";
  }

  private get canListen() {
    return this.output && (!this.checkingRoutes || this.stream?.muted === false) && this.playing && this.status?.type !== "mjpeg" && this.status?.hasAudio === true &&
      typeof this.media?.play === "function";
  }

  private get canTalk() {
    return this.talking || (!this.checkingRoutes && this.input && this.permission?.state !== "denied" &&
      !this.revoked && this.playing && this.supportsTalk && this.status?.type === "web_rtc" &&
      typeof this.stream?.toggleMicrophone === "function" && window.isSecureContext && typeof navigator.mediaDevices?.getUserMedia === "function" && this.microphone !== "denied");
  }

  private start = (e: PointerEvent): void => {
    this.cancel();
    const button = e.target instanceof Element ? e.target.closest("button") : null;
    if (!this.armed || !e.isPrimary || e.button !== 0 || !button || button.disabled) return;
    this.down = { pointerId: e.pointerId, clientX: e.clientX, clientY: e.clientY, button,
      player: this.stream, talking: this.talking, muted: this.stream?.muted };
    button.setPointerCapture?.(e.pointerId);
    if (button.id !== "unlock" || !this.canUnlock) return;
    button.classList.add("holding");
    this.holdUntil = performance.now() + 1000;
  };

  private move = (e: PointerEvent): void => {
    const d = this.down;
    if (!d || d.pointerId !== e.pointerId) return;
    const rect = d.button.getBoundingClientRect();
    if (Math.hypot(e.clientX - d.clientX, e.clientY - d.clientY) > 10 ||
      e.clientX < rect.left || e.clientX > rect.right || e.clientY < rect.top || e.clientY > rect.bottom) this.cancel();
  };

  private cancel = (): void => {
    this.holdUntil = 0;
    this.dialog.querySelector(".holding")?.classList.remove("holding");
    this.down = undefined;
  };

  private end = (e: PointerEvent): void => {
    this.move(e);
    if (!this.down || this.down.pointerId !== e.pointerId) return;
    const { button, player, talking, muted } = this.down;
    this.cancel();
    if (!this.armed || button.disabled) return;
    if (button.id === "hangup") return this.close();
    if (!player || player !== this.stream || !this.active || this.revoked) return;
    this.audioFailed = false;
    const fail = () => {
      if (player !== this.stream) return;
      this.audioFailed = true;
      this.draw();
    };
    if (button.id === "talk" && this.canTalk) {
      const request = ++this.micRequest;
      if (talking !== this.talking) return;
      const rejected = () => { if (request === this.micRequest) fail(); };
      player.toggleMicrophone?.().then(() => {
        if (!talking && !this.talking && this.microphone !== "denied") rejected();
      }, rejected);
    }
    const video = this.media;
    if (button.id === "listen" && video && this.canListen && muted === player.muted) {
      const request = ++this.listenRequest;
      video.muted = player.muted = !muted;
      if (!video.muted) video.play().catch(() => {
        if (request !== this.listenRequest) return;
        player.muted = video.muted = true;
        fail();
      });
    }
    this.draw();
  };

  private unlock(): void {
    const fail = () => {
      if (this.pending !== request) return;
      window.clearTimeout(request);
      this.pending = 0;
      this.failure = window.setTimeout(() => { this.failure = 0; this.draw(); }, 4000);
      this.draw();
    };
    window.clearTimeout(this.failure);
    this.failure = 0;
    const request = this.pending = window.setTimeout(fail, 5000);
    this.draw();
    this.hass.callService("lock", "unlock", {}, { entity_id: this.config.lock }).catch(fail);
  }

  private draw(): void {
    const lang = this.hass.locale.language;
    const [talk, listen, stop, mute, hold, unlocked, unavailable, unsupported, audioError, snapshot, lockError, noAudio, locked] = words[languageOf(lang)];
    const camera = this.hass.states[this.config.camera];
    const picture = this.picture;
    const session = this.session;
    const listenable = this.canListen;
    const talkable = this.canTalk;
    const message = !this.hass.connected ? t(lang, "connecting") :
      !this.available || (this.fallback && !picture) ? unavailable :
      picture ? snapshot : this.audioFailed ? audioError : !this.status || this.status.connecting ? t(lang, "connecting_short") :
      talkable ? "" : listenable ? unsupported : noAudio;
    const ready = this.armed && this.active && !this.revoked;
    const listening = this.stream?.muted === false;
    const lock = this.revoked ? undefined : this.lock?.state;
    const unlock = this.canUnlock;
    const showAudio = listenable || talkable;
    const showLock = unlock || this.pending || lock === "unlocked";
    render(html`<style>${styles}</style>
      <header><span>${camera?.attributes.friendly_name ?? this.config.camera}</span>
        <button id="hangup" aria-label=${t(lang, "close_action")} ?disabled=${!this.armed}>✕</button></header>
      <section>${this.stream ?? (picture ? html`<img src=${picture} alt=${snapshot} @error=${() => {
        if (session === this.session) { this.picture = undefined; this.draw(); }
      }}>` : "")}</section>
      <output>${this.failure && !this.fallback ? t(lang, "not_responding") : message}</output>
      <footer ?hidden=${!showAudio && !showLock}>
        <button id="listen" ?hidden=${!listenable} aria-pressed=${listening} ?disabled=${!ready || !listenable}>${listening ? mute : listen}</button>
        <button id="talk" ?hidden=${!talkable} aria-pressed=${this.talking} ?disabled=${!ready || !talkable}>${this.talking ? stop : talk}</button>
        ${this.config.lock ? html`<button id="unlock" ?hidden=${!showLock} class=${this.pending ? "pending" : ""} ?disabled=${!unlock}>
          ${this.pending ? t(lang, "unlocking") : lock === "unlocked" ? unlocked : unlock ? html`${t(lang, "unlock")}<small>${hold}</small>` : lock === "locked" ? locked : lockError}<i></i>
        </button>` : ""}
      </footer>`, this.dialog);
  }
}
