import { afterEach, describe, expect, it } from "vitest";
import "../src/index";
import "../src/panel";
import "../src/details/index";
import type { HomeAssistant } from "../src/hass";
import { generateDashboard } from "../src/strategy";
import { fakeHass } from "./fake-hass";

type Panel = HTMLElement & { hass: HomeAssistant; panel: unknown; jump(i: number): void };

const settle = async (ms = 100) => new Promise((resolve) => setTimeout(resolve, ms));

const make = () => {
  const hass = fakeHass({
    areas: [["study", "Study"]],
    entities: [
      { id: "scene.evening", state: "2026-12-02T00:00:00Z" },
      { id: "light.lamp", area: "study", state: "off", attributes: { supported_color_modes: ["color_temp"] } },
    ],
  });
  const calls: string[] = [];
  hass.callService = (async (domain: string, service: string) => {
    calls.push(`${domain}.${service}`);
  }) as HomeAssistant["callService"];
  hass.connection.sendMessagePromise = (async () => ({ strategy: { type: "custom:wallview", hold_scenes: ["scene.evening"] } })) as never;
  return { hass, calls };
};

const mount = async (hass: HomeAssistant): Promise<Panel> => {
  const panel = document.createElement("wallview-panel-impl") as Panel;
  panel.panel = { component_name: "custom", url_path: "wallview", config: { version: "test", dashboard: "own" } };
  panel.hass = hass;
  document.body.append(panel);
  await settle(300);
  return panel;
};

const sceneNode = (panel: Panel): HTMLElement => {
  const home = panel.shadowRoot!.querySelector("wallview-home")!;
  return home.shadowRoot!.querySelector(".scene[data-hold]") as HTMLElement;
};

const press = (node: HTMLElement) => node.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 1, isPrimary: true, bubbles: true, composed: true, clientX: 10, clientY: 10 }));

afterEach(() => {
  document.body.replaceChildren();
});

describe("a hold on Home while the panel changes around it", () => {
  it("runs after the full hold", async () => {
    const { hass, calls } = make();
    const panel = await mount(hass);
    press(sceneNode(panel));
    await settle(1200);
    expect(calls).toEqual(["scene.turn_on"]);
  });

  it("does not run when a detail screen opens over it", async () => {
    const { hass, calls } = make();
    const panel = await mount(hass);
    press(sceneNode(panel));
    await settle(300);
    panel.dispatchEvent(new CustomEvent("wallview-details", { cancelable: true, detail: { config: { type: "custom:wallview-tile", entity: "light.lamp" } } }));
    await settle(1200);
    expect(calls).toEqual([]);
  });

  it("does not run when the pager moves to another page", async () => {
    const { hass, calls } = make();
    const panel = await mount(hass);
    press(sceneNode(panel));
    await settle(300);
    panel.jump(1);
    await settle(1200);
    expect(calls).toEqual([]);
  });
});

describe("a hold while the display is off", () => {
  const home = () => {
    const hass = fakeHass({
      areas: [["study", "Study"]],
      entities: [
        { id: "scene.evening", state: "2026-12-02T00:00:00Z" },
        { id: "light.display", device: "panel", state: "on" },
        { id: "light.lamp", area: "study", state: "off", attributes: { supported_color_modes: ["color_temp"] } },
      ],
    });
    const calls: string[] = [];
    hass.callService = (async (domain: string, service: string) => {
      calls.push(`${domain}.${service}`);
    }) as HomeAssistant["callService"];
    const dashboard = generateDashboard({ panel: "panel", hold_scenes: ["scene.evening"] }, hass);
    hass.connection.sendMessagePromise = (async () => dashboard) as never;
    return { hass, calls, dashboard };
  };

  const set = (panel: Panel, hass: HomeAssistant, id: string, state: string): HomeAssistant => {
    const next = { ...hass, states: { ...hass.states, [id]: { ...hass.states[id], state } } };
    panel.hass = next;
    return next;
  };

  it.each([true, false])("blocks holds after remount and accepts a fresh wake touch (off before removal: %s)", async (before) => {
    const { hass, calls } = home();
    const panel = await mount(hass);
    if (!before) panel.remove();
    const off = set(panel, hass, "light.display", "off");
    if (before) panel.remove();
    document.body.append(panel);
    await settle();
    press(sceneNode(panel));
    await settle(1200);
    expect(calls).toEqual([]);
    set(panel, off, "light.display", "on");
    press(sceneNode(panel));
    await settle(1200);
    expect(calls).toEqual(["scene.turn_on"]);
  });

  it("does not start a hold on a panel whose display is already off", async () => {
    const { hass, calls } = home();
    const panel = await mount(hass);
    set(panel, hass, "light.display", "off");
    await settle(100);
    press(sceneNode(panel));
    await settle(1200);
    expect(calls).toEqual([]);
  });

  it("does not run when the display goes off during the hold", async () => {
    const { hass, calls } = home();
    const panel = await mount(hass);
    press(sceneNode(panel));
    await settle(300);
    set(panel, hass, "light.display", "off");
    await settle(1200);
    expect(calls).toEqual([]);
  });

  it("does not run for a finger that was already down when the display woke", async () => {
    const { hass, calls } = home();
    const panel = await mount(hass);
    const off = set(panel, hass, "light.display", "off");
    await settle(100);
    press(sceneNode(panel));
    set(panel, off, "light.display", "on");
    await settle(1200);
    expect(calls).toEqual([]);
  });

  it("runs for a fresh touch after the display woke", async () => {
    const { hass, calls } = home();
    const panel = await mount(hass);
    const off = set(panel, hass, "light.display", "off");
    await settle(100);
    set(panel, off, "light.display", "on");
    await settle(100);
    press(sceneNode(panel));
    await settle(1200);
    expect(calls).toEqual(["scene.turn_on"]);
  });

  it("goes on when a card on another page is hidden", async () => {
    const { hass, calls, dashboard } = home();
    const room = dashboard.views.find((view) => view.area === "study")!;
    (room.cards[0] as unknown as Record<string, unknown>).visibility = [{ condition: "state", entity: "light.lamp", state: "off" }];
    const panel = await mount(hass);
    press(sceneNode(panel));
    await settle(300);
    set(panel, hass, "light.lamp", "on");
    await settle(1200);
    expect(calls).toEqual(["scene.turn_on"]);
  });
});
