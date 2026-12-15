import { afterEach, describe, expect, it, vi } from "vitest";
import "../src/index";
import type { HomeAssistant } from "../src/hass";
import { fakeHass } from "./fake-hass";

type Home = HTMLElement & {
  hass: HomeAssistant;
  setConfig(config: Record<string, unknown>): void;
  onTap(button: HTMLElement): void;
  updateComplete: Promise<boolean>;
};

const config = { type: "custom:wallview-home" };

const mount = async () => {
  const hass = fakeHass({ areas: [["hall", "Hall"]], entities: [{ id: "light.hall", area: "hall", state: "on" }] });
  const call = vi.spyOn(hass, "callService");
  const home = document.createElement("wallview-home") as Home;
  home.setConfig(config);
  home.hass = hass;
  document.body.append(home);
  await home.updateComplete;
  const button = (key: string) => home.shadowRoot!.querySelector<HTMLElement>(`[data-press="${key}"]`)!;
  return { home, call, button };
};

afterEach(() => {
  document.body.replaceChildren();
  vi.useRealTimers();
});

describe("Home light actions", () => {
  it.each(["detach", "change config", "late timer", "failure"])("discards stale Undo after %s", async (reason) => {
    vi.useFakeTimers();
    const { home, call, button } = await mount();
    if (reason === "failure") call.mockRejectedValueOnce(new Error("refused"));
    home.onTap(button("off"));
    const undo = document.createElement("button");
    undo.dataset.press = "undo";
    await home.updateComplete;
    if (reason === "detach") {
      home.remove();
      document.body.append(home);
    }
    if (reason === "change config") home.setConfig({ ...config });
    vi.setSystemTime(Date.now() + (reason === "late timer" ? 6001 : 700));
    home.onTap(undo);
    await home.updateComplete;
    expect(call).toHaveBeenCalledTimes(1);
    expect(button("undo")).toBeNull();
  });

  it("ignores a late failure of the command before Undo", async () => {
    vi.useFakeTimers();
    const { home, call, button } = await mount();
    let reject!: (error: Error) => void;
    call.mockImplementationOnce(() => new Promise((_, fail) => { reject = fail; }));
    const events: boolean[] = [];
    home.addEventListener("wallview-pending", (event) => events.push((event as CustomEvent).detail.on));
    home.onTap(button("off"));
    await home.updateComplete;
    vi.advanceTimersByTime(700);
    home.onTap(button("undo"));
    reject(new Error("late"));
    await home.updateComplete;
    expect(events).toEqual([true, true]);
  });

  it("allows one restore during the six-second window", async () => {
    vi.useFakeTimers();
    const { home, call, button } = await mount();
    home.onTap(button("off"));
    await home.updateComplete;
    const undo = button("undo");
    home.onTap(undo);
    expect(call).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(700);
    home.onTap(undo);
    home.onTap(undo);
    expect(call).toHaveBeenCalledTimes(2);
    expect(call).toHaveBeenLastCalledWith("light", "turn_on", {}, { entity_id: ["light.hall"] });
  });
});
