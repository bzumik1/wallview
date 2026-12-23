import { afterEach, describe, expect, it } from "vitest";
import "../src/index";
import "../src/panel";
import "../src/details/index";
import type { HomeAssistant } from "../src/hass";
import { fakeHass } from "./fake-hass";

type Panel = HTMLElement & { hass: HomeAssistant; panel: unknown; jump(i: number): void };
type Detail = HTMLElement & { onPress(action: string): void };
type Group = HTMLElement & { hass: HomeAssistant; setConfig(config: unknown): void };
type Element$ = HTMLElement & { hass: HomeAssistant; offline: boolean; overlay: boolean; setConfig(config: unknown): void; onPress(action: string): void };
type Card = HTMLElement & { config: { entity?: string }; onTap(target: HTMLElement): void };

const settle = async (rounds = 5) => {
  for (let i = 0; i < rounds; i++) await new Promise((r) => setTimeout(r, 20));
};

const home = () =>
  fakeHass({
    areas: [["living_room", "Living room"], ["study", "Study"]],
    entities: [
      { id: "cover.blinds", area: "living_room", state: "unavailable", attributes: { supported_features: 15 } },
      { id: "cover.window", area: "living_room", state: "open", attributes: { supported_features: 3, current_position: 100 } },
      { id: "cover.slats", area: "study", state: "open", attributes: { supported_features: 19, current_tilt_position: 50 } },
      { id: "climate.floor", area: "living_room", state: "unavailable", attributes: { temperature: 21, hvac_modes: ["heat"] } },
      { id: "media_player.speaker", area: "living_room", state: "playing", attributes: { supported_features: 16385 } },
      { id: "lock.front", area: "living_room", state: "unavailable" },
      { id: "light.lamp", area: "study", state: "off" },
    ],
  });

const mount = async (hass: HomeAssistant): Promise<Panel> => {
  const panel = document.createElement("wallview-panel-impl") as Panel;
  panel.panel = { component_name: "custom", url_path: "wallview", config: { version: "test" } };
  panel.hass = hass;
  document.body.append(panel);
  await settle();
  return panel;
};

const open = async (panel: Panel, entity: string) => {
  panel.dispatchEvent(new CustomEvent("wallview-details", { cancelable: true, detail: { config: { type: "custom:wallview-tile", entity } } }));
  await settle();
};

const top = (panel: Panel): Detail =>
  [...panel.shadowRoot!.querySelectorAll(".ov.open")]
    .map((overlay) => overlay as HTMLElement)
    .sort((a, b) => Number(a.style.zIndex) - Number(b.style.zIndex))
    .at(-1)!.firstElementChild as Detail;

const parentOf = (node: Element): Element | null => {
  if (node.parentElement) return node.parentElement;
  const root = node.getRootNode();
  return root instanceof ShadowRoot ? root.host : null;
};

const effectiveOpacity = (node: Element): number => {
  let opacity = 1;
  for (let current: Element | null = node; current; current = parentOf(current)) opacity *= Number(getComputedStyle(current).opacity || 1);
  return Math.round(opacity * 1000) / 1000;
};

const disabledControls = (root: ParentNode): Element[] => {
  const found: Element[] = [];
  const walk = (node: ParentNode) => {
    for (const element of node.querySelectorAll("*")) {
      if (element.hasAttribute("disabled") && !element.classList.contains("done")) found.push(element);
      if (element.shadowRoot) walk(element.shadowRoot);
    }
  };
  walk(root);
  return found;
};

const describeControl = (element: Element, index: number) => `${index} ${(element.getRootNode() as ShadowRoot).host?.localName} ${element.localName}.${[...element.classList].join(".")}[${element.getAttribute("data-press")}]`;

const opacities = (root: ParentNode): [string, number][] => disabledControls(root).map((element, index) => [describeControl(element, index), effectiveOpacity(element)]);

const has = (values: [string, number][], part: string) => values.some(([key]) => key.includes(part));

const notAt = (values: [string, number][], opacity: number) => values.filter(([, value]) => value !== opacity);

afterEach(() => {
  document.body.replaceChildren();
});

describe("a disabled control dims once", () => {
  it("is at 45 % on tiles and in details", async () => {
    const panel = await mount(home());
    panel.jump(1);
    await settle();
    await open(panel, "climate.floor");
    await open(panel, "media_player.speaker");
    await open(panel, "cover.blinds");
    await open(panel, "lock.front");
    await open(panel, "cover.slats");
    top(panel).onPress("tilt-open");
    await settle();
    const values = opacities(panel.shadowRoot!);
    expect(has(values, " wallview-tile ")).toBe(true);
    expect(has(values, "round.minus")).toBe(true);
    expect(has(values, "[prev]")).toBe(true);
    expect(has(values, "btn.pending[tilt-close]")).toBe(true);
    expect(notAt(values, 0.45)).toEqual([]);
  });

  it("is at 45 % on a group while its stop arms", async () => {
    const group = document.createElement("wallview-group") as Group;
    group.setConfig({ type: "custom:wallview-group", entities: ["cover.left", "cover.right"] });
    group.hass = fakeHass({
      areas: [],
      entities: [
        { id: "cover.left", state: "opening", attributes: { supported_features: 15 } },
        { id: "cover.right", state: "open", attributes: { supported_features: 15 } },
      ],
    });
    document.body.append(group);
    await settle();
    const values = opacities(document.body);
    expect(has(values, "wallview-group button.stop[stop]")).toBe(true);
    expect(notAt(values, 0.45)).toEqual([]);
  });

  it("is not dimmed a second time while the page is offline", async () => {
    const hass = home();
    const panel = await mount(hass);
    panel.jump(1);
    await settle();
    await open(panel, "media_player.speaker");
    await open(panel, "climate.floor");
    panel.hass = { ...hass, connected: false };
    window.dispatchEvent(new Event("pointerdown"));
    await settle();
    expect(panel.hasAttribute("offline")).toBe(true);
    const values = opacities(panel.shadowRoot!);
    expect(has(values, " wallview-tile ")).toBe(true);
    expect(has(values, "[prev]")).toBe(true);
    expect(notAt(values, 0.45)).toEqual([]);
  });
});

const ownOpacity = (element: Element): number => Number(getComputedStyle(element).opacity || 1);

const inert = (node: Element): boolean => {
  for (let current: Element | null = node; current; current = parentOf(current)) if (getComputedStyle(current).pointerEvents === "none") return true;
  return false;
};

const standalone = async (tag: string, config: Record<string, unknown>, hass: HomeAssistant, overlay = false): Promise<Element$> => {
  const element = document.createElement(tag) as Element$;
  if (overlay) element.overlay = true;
  element.setConfig(config);
  element.hass = hass;
  document.body.append(element);
  await settle();
  return element;
};

const record = (hass: HomeAssistant): unknown[][] => {
  const sent: unknown[][] = [];
  hass.callService = (async (...args: unknown[]) => {
    sent.push(args);
  }) as HomeAssistant["callService"];
  return sent;
};

const tap = (element: HTMLElement, target: Element) => (element as unknown as { tap(target: Element): void }).tap(target);

const cards = (root: ParentNode): Card[] => {
  const found: Card[] = [];
  const walk = (node: ParentNode) => {
    for (const element of node.querySelectorAll("*")) {
      if (element.localName === "wallview-tile") found.push(element as Card);
      if (element.shadowRoot) walk(element.shadowRoot);
    }
  };
  walk(root);
  return found;
};

const gone = () =>
  fakeHass({
    areas: [],
    entities: [
      { id: "light.gone", state: "unavailable", attributes: { supported_color_modes: ["hs", "color_temp"], min_color_temp_kelvin: 2000, max_color_temp_kelvin: 6500 } },
      { id: "media_player.gone", state: "unavailable", attributes: { supported_features: 16437 } },
      { id: "climate.gone", state: "unavailable", attributes: { temperature: 21, hvac_modes: ["off", "heat", "auto"] } },
      { id: "cover.gone", state: "unavailable", attributes: { supported_features: 15 } },
      { id: "cover.away", state: "unavailable", attributes: { supported_features: 15 } },
      { id: "climate.ok", state: "heat", attributes: { temperature: 21, hvac_modes: ["off", "heat", "auto"], min_temp: 7, max_temp: 35, target_temp_step: 0.5 } },
      { id: "light.on", state: "on", attributes: { brightness: 128 } },
      { id: "scene.evening", state: "2026-12-02T00:00:00Z" },
      { id: "scene.gone", state: "unavailable" },
      { id: "lock.gone", state: "unavailable" },
    ],
  });

describe("an inactive control does nothing", () => {
  it("dims an unavailable entity's details once, makes them inert and sends nothing", async () => {
    for (const [tag, entity] of [
      ["wallview-dimmer-impl", "light.gone"],
      ["wallview-media-impl", "media_player.gone"],
      ["wallview-climate-impl", "climate.gone"],
      ["wallview-cover-impl", "cover.gone"],
      ["wallview-lock-impl", "lock.gone"],
    ]) {
      const hass = gone();
      const sent = record(hass);
      const detail = await standalone(tag, { type: "custom:wallview-tile", entity }, hass);
      expect(detail.hasAttribute("unavailable")).toBe(true);
      const controls = [...detail.shadowRoot!.querySelectorAll("[data-press]")];
      expect(controls.length).toBeGreaterThan(0);
      expect(controls.map((control, index) => [describeControl(control, index), effectiveOpacity(control), inert(control)]).filter(([, opacity, blocked]) => opacity !== 0.45 || !blocked)).toEqual([]);
      for (const control of controls) tap(detail, control);
      await settle(2);
      expect(sent).toEqual([]);
      detail.remove();
    }
  });

  it("keeps a pending value at 45 % while offline, in a detail and on a tile", async () => {
    const hass = gone();
    record(hass);
    const climate = await standalone("wallview-climate-impl", { type: "custom:wallview-tile", entity: "climate.ok" }, hass, true);
    climate.onPress("plus");
    await settle(1);
    climate.offline = true;
    await settle(1);
    const value = climate.shadowRoot!.querySelector(".num.pending")!;
    expect(ownOpacity(climate.shadowRoot!.querySelector(".target")!)).toBe(0.45);
    expect(ownOpacity(value)).toBe(1);
    expect(effectiveOpacity(value)).toBe(0.45);

    const home$ = home();
    const panel = await mount(home$);
    const tile = [...panel.shadowRoot!.querySelectorAll("wallview-tile")].find(node => (node as unknown as { config: { entity: string } }).config.entity === "light.lamp")!;
    panel.jump(Number(tile.closest<HTMLElement>(".page")!.dataset.index));
    await settle();
    const lamp = cards(panel.shadowRoot!).find((card) => card.config.entity === "light.lamp")!;
    lamp.onTap(lamp.shadowRoot!.querySelector("[data-press=body]") as HTMLElement);
    await settle(1);
    panel.hass = { ...home$, connected: false };
    window.dispatchEvent(new Event("pointerdown"));
    await settle();
    const pending = lamp.shadowRoot!.querySelector(".pending")!;
    expect(ownOpacity(pending)).toBe(1);
    expect(ownOpacity(panel.shadowRoot!.querySelector(".grid")!)).toBe(0.45);
    expect(effectiveOpacity(pending)).toBe(0.45);
  });

  it("dims the page once while offline: the grid at 45 %, its disabled buttons at full", async () => {
    const hass = home();
    const panel = await mount(hass);
    panel.jump(1);
    await settle();
    await open(panel, "media_player.speaker");
    panel.hass = { ...hass, connected: false };
    window.dispatchEvent(new Event("pointerdown"));
    await settle();
    expect(ownOpacity(panel.shadowRoot!.querySelector(".grid")!)).toBe(0.45);
    const media = top(panel);
    expect(ownOpacity(media.shadowRoot!.querySelector(".ctl")!)).toBe(0.45);
    const inTiles = disabledControls(panel.shadowRoot!).filter((control) => (control.getRootNode() as ShadowRoot).host?.localName === "wallview-tile");
    const inMedia = [...media.shadowRoot!.querySelectorAll(".ctl [disabled]")];
    expect(inTiles.length).toBeGreaterThan(0);
    expect(inMedia.length).toBeGreaterThan(0);
    expect([...inTiles, ...inMedia].map(ownOpacity)).toEqual([...inTiles, ...inMedia].map(() => 1));
    expect([...media.shadowRoot!.querySelectorAll(".ctl")].every(inert)).toBe(true);
  });

  it("dims nothing before the offline state shows, but sends nothing either", async () => {
    const hass = home();
    const sent = record(hass);
    const panel = await mount(hass);
    const tile = [...panel.shadowRoot!.querySelectorAll("wallview-tile")].find(node => (node as unknown as { config: { entity: string } }).config.entity === "cover.window")!;
    panel.jump(Number(tile.closest<HTMLElement>(".page")!.dataset.index));
    await settle();
    const window$ = cards(panel.shadowRoot!).find((card) => card.config.entity === "cover.window")!;
    panel.hass = { ...hass, connected: false };
    await settle(1);
    expect(panel.hasAttribute("offline")).toBe(false);
    const buttons = [...window$.shadowRoot!.querySelectorAll(".btns button")] as HTMLElement[];
    expect(buttons.length).toBeGreaterThan(0);
    expect(buttons.map((button) => [button.hasAttribute("disabled"), effectiveOpacity(button)])).toEqual(buttons.map(() => [false, 1]));
    for (const button of buttons) window$.onTap(button);
    expect(sent).toEqual([]);
    window.dispatchEvent(new Event("pointerdown"));
    await settle();
    expect(panel.hasAttribute("offline")).toBe(true);
    const shown = [...window$.shadowRoot!.querySelectorAll(".btns button")] as HTMLElement[];
    expect(shown.map((button) => button.hasAttribute("disabled"))).toEqual(shown.map(() => true));
  });

  it("lets the rooms be opened while offline", async () => {
    const hass = gone();
    const rooms = await standalone("wallview-rooms-impl", { type: "custom:wallview-rooms", entity: "", rooms: [{ page: 0, name: "Home" }, { page: 1, name: "Study", area: "study" }], current: 0 }, hass, true);
    rooms.hass = { ...hass, connected: false };
    rooms.offline = true;
    await settle(1);
    const room = rooms.shadowRoot!.querySelector('[data-press="page:1"]')!;
    expect([effectiveOpacity(room), inert(room)]).toEqual([1, false]);
    const jumps: number[] = [];
    rooms.addEventListener("wallview-jump", (event) => jumps.push((event as CustomEvent).detail.page));
    tap(rooms, room);
    expect(jumps).toEqual([1]);
  });

  it("drops a debounced value that comes due after Home Assistant disconnects", async () => {
    const hass = gone();
    const sent = record(hass);
    const climate = await standalone("wallview-climate-impl", { type: "custom:wallview-tile", entity: "climate.ok" }, hass, true);
    climate.onPress("plus");
    climate.hass = { ...hass, connected: false };
    await settle(50);
    expect(sent).toEqual([]);
    climate.hass = hass;
    await settle(1);
    climate.onPress("plus");
    climate.hass = { ...hass, connected: false };
    await settle(1);
    climate.remove();
    expect(sent).toEqual([]);
  });

  it("shows Home Assistant's target again after dropping one", async () => {
    const hass = gone();
    let calls = 0;
    hass.callService = (async () => {
      calls++;
    }) as HomeAssistant["callService"];
    const climate = await standalone("wallview-climate-impl", { type: "custom:wallview-tile", entity: "climate.ok" }, hass, true);
    climate.onPress("plus");
    await settle(45);
    expect(calls).toBe(1);
    climate.onPress("plus");
    climate.hass = { ...hass, connected: false };
    await settle(45);
    expect(calls).toBe(1);
    expect(climate.shadowRoot!.querySelector(".num.pending")).toBe(null);
    expect((climate as unknown as { expect: { items: Map<string, unknown> } }).expect.items.has("target")).toBe(false);
  });

  it("drops a throttled colour and a released level or volume while inactive and shows Home Assistant's value", async () => {
    const hass = fakeHass({
      areas: [],
      entities: [
        { id: "light.colour", state: "on", attributes: { brightness: 128, supported_color_modes: ["hs"], color_mode: "hs", hs_color: [30, 80] } },
        { id: "media_player.speaker", state: "playing", attributes: { supported_features: 16437, volume_level: 0.2 } },
      ],
    });
    const sent = record(hass);
    const dimmer = await standalone("wallview-dimmer-impl", { type: "custom:wallview-tile", entity: "light.colour" }, hass, true);
    dimmer.onPress("colour");
    await settle(1);
    dimmer.onPress("field:0");
    dimmer.onPress("field:1");
    dimmer.hass = { ...hass, connected: false };
    await settle(20);
    expect(sent.length).toBe(1);
    const level = dimmer as unknown as { level: number; ignoreUntil: number; send(final: boolean): void };
    level.level = 90;
    level.ignoreUntil = Date.now() + 1000;
    level.send(true);
    await settle(1);
    expect(sent.length).toBe(1);
    expect(level.level).toBe(50);

    const media = await standalone("wallview-media-impl", { type: "custom:wallview-tile", entity: "media_player.speaker" }, { ...hass, connected: false }, true);
    const volume = media as unknown as { volume?: number; ignoreUntil: number; sendVolume(): void };
    volume.volume = 0.8;
    volume.ignoreUntil = Date.now() + 1000;
    volume.sendVolume();
    await settle(1);
    expect(sent.length).toBe(1);
    expect(volume.volume).toBe(undefined);
  });

  it("does not start a hold fill on an inactive control", async () => {
    const hass = fakeHass({ areas: [], entities: [{ id: "lock.door", state: "locked" }] });
    const lock = await standalone("wallview-lock-impl", { type: "custom:wallview-tile", entity: "lock.door" }, hass, true);
    lock.hass = { ...hass, connected: false };
    await settle(1);
    const target = lock.shadowRoot!.querySelector("[data-hold]") as HTMLElement | null;
    expect(target).not.toBe(null);
    expect(target!.hasAttribute("disabled")).toBe(false);
    target!.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 1, isPrimary: true, bubbles: true, composed: true }));
    expect(target!.hasAttribute("data-holding")).toBe(false);
  });

  it("says it is connecting in a detail used as a plain card", async () => {
    const hass = gone();
    const climate = await standalone("wallview-climate-impl", { type: "custom:wallview-tile", entity: "climate.ok" }, hass);
    climate.hass = { ...hass, connected: false };
    await settle(1);
    expect(climate.shadowRoot!.querySelector(".bar .st")!.textContent).toBe("Connecting to Home Assistant…");
  });

  it("does not show a press on an inactive control", async () => {
    const hass = gone();
    const climate = await standalone("wallview-climate-impl", { type: "custom:wallview-tile", entity: "climate.gone" }, hass);
    const press = (climate as unknown as { press: { handlers: { pressed(target: Element, on: boolean): void } } }).press;
    const button = climate.shadowRoot!.querySelector(".round")!;
    press.handlers.pressed(button, true);
    expect(button.hasAttribute("data-pressed")).toBe(false);
  });

  it("lets the climate modes be left while offline", async () => {
    const hass = gone();
    const climate = await standalone("wallview-climate-impl", { type: "custom:wallview-tile", entity: "climate.ok" }, hass, true);
    climate.onPress("more");
    await settle(1);
    climate.hass = { ...hass, connected: false };
    climate.offline = true;
    await settle(1);
    const back = climate.shadowRoot!.querySelector("[data-press=modes-back]")!;
    expect(getComputedStyle(back).pointerEvents).toBe("auto");
    tap(climate, back);
    await settle(1);
    expect(climate.shadowRoot!.querySelector("[data-press=modes-back]")).toBe(null);
    expect(climate.shadowRoot!.querySelector(".round")).not.toBe(null);
  });

  it("dims Home's unavailable scene and a running scene while offline once", async () => {
    const hass = gone();
    const sent = record(hass);
    const card = await standalone("wallview-home", { type: "custom:wallview-home", scenes: ["scene.evening", "scene.gone"] }, hass);
    const scene = (id: string) => card.shadowRoot!.querySelector(`[data-press="scene:${id}"]`) as HTMLElement;
    expect([effectiveOpacity(scene("scene.gone")), inert(scene("scene.gone"))]).toEqual([0.45, true]);
    (card as unknown as Card).onTap(scene("scene.gone"));
    expect(sent).toEqual([]);
    hass.callService = (() => new Promise(() => undefined)) as HomeAssistant["callService"];
    (card as unknown as Card).onTap(scene("scene.evening"));
    await settle(1);
    expect(scene("scene.evening").classList.contains("pending")).toBe(true);
    card.hass = { ...hass, connected: false };
    await settle(1);
    expect([effectiveOpacity(scene("scene.evening")), inert(scene("scene.evening"))]).toEqual([0.45, true]);
  });

  it("disables a blinds group whose members are all unavailable", async () => {
    const hass = gone();
    const sent = record(hass);
    const group = await standalone("wallview-group", { type: "custom:wallview-group", entities: ["cover.gone", "cover.away"] }, hass);
    const buttons = [...group.shadowRoot!.querySelectorAll(".btns button")] as HTMLElement[];
    expect(buttons.map((button) => [button.hasAttribute("disabled"), effectiveOpacity(button)])).toEqual([
      [true, 0.45],
      [true, 0.45],
    ]);
    let opened = 0;
    group.addEventListener("wallview-details", () => opened++);
    for (const button of buttons) (group as unknown as Card).onTap(button);
    expect(sent).toEqual([]);
    expect(opened).toBe(0);
  });

  it("dims an unavailable row of a list once and leaves the others live", async () => {
    const hass = gone();
    const sent = record(hass);
    const list = await standalone("wallview-list-impl", { type: "custom:wallview-list", entity: "light.gone", entities: ["light.gone", "light.on"] }, hass);
    expect(list.hasAttribute("unavailable")).toBe(false);
    const row = list.shadowRoot!.querySelector('[data-press="row:light.gone"]')!;
    const live = list.shadowRoot!.querySelector('[data-press="row:light.on"]')!;
    expect([effectiveOpacity(row), inert(row)]).toEqual([0.45, true]);
    expect([effectiveOpacity(live), inert(live)]).toEqual([1, false]);
    tap(list, row);
    expect(sent).toEqual([]);
    tap(list, live);
    expect(sent.length).toBe(1);
  });

  it("keeps a pending line in a row that became unavailable at 45 %", async () => {
    const hass = gone();
    hass.callService = (() => new Promise(() => undefined)) as HomeAssistant["callService"];
    const list = await standalone("wallview-list-impl", { type: "custom:wallview-list", entity: "light.gone", entities: ["light.gone", "light.on"] }, hass);
    tap(list, list.shadowRoot!.querySelector('[data-press="row:light.on"]')!);
    await settle(1);
    list.hass = { ...hass, states: { ...hass.states, "light.on": { ...hass.states["light.on"], state: "unavailable" } } };
    await settle(1);
    const pending = list.shadowRoot!.querySelector('[data-press="row:light.on"] .pending');
    expect(pending).not.toBe(null);
    expect(effectiveOpacity(pending!)).toBe(0.45);
  });

  it("dims a detail used as a plain card when Home Assistant disconnects", async () => {
    const hass = gone();
    const sent = record(hass);
    const climate = await standalone("wallview-climate-impl", { type: "custom:wallview-tile", entity: "climate.ok" }, hass);
    climate.hass = { ...hass, connected: false };
    await settle(1);
    const buttons = [...climate.shadowRoot!.querySelectorAll(".round")];
    expect(buttons.map((button) => [button.hasAttribute("disabled"), effectiveOpacity(button), inert(button)])).toEqual(buttons.map(() => [true, 0.45, true]));
    for (const button of buttons) tap(climate, button);
    await settle(2);
    expect(sent).toEqual([]);
  });
});
