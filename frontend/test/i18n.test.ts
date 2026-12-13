import { describe, expect, it } from "vitest";
import { languageOf, lights, lightsOn, t } from "../src/i18n";

describe("French", () => {
  it("is chosen for any French locale", () => {
    expect(languageOf("fr")).toBe("fr");
    expect(languageOf("fr-FR")).toBe("fr");
    expect(languageOf("fr-ca")).toBe("fr");
    expect(languageOf("de")).toBe("en");
  });

  it("has its own strings and plurals", () => {
    expect(t("fr", "all_lights_off")).toBe("Tout est éteint");
    expect(t("fr-FR", "turn_off")).toBe("Éteindre");
    expect(lightsOn("fr", 1)).toBe("lumière");
    expect(lightsOn("fr", 3)).toBe("lumières");
    expect(lights("fr", 2)).toBe("2 lumières");
  });
});
