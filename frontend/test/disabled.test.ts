import { afterEach, describe, expect, it } from "vitest";
import "../src/index";
import "../src/panel";
import "../src/details/index";
import type { HomeAssistant } from "../src/hass";
import { fakeHass } from "./fake-hass";

type Panel = HTMLElement & { hass: HomeAssistant; panel: unknown; jump(i: number): void };
type Detail = HTMLElement & { onPress(action: string): void };
type Group = HTMLElement & { hass: HomeAssistant; setConfig(config: unknown): void };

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
