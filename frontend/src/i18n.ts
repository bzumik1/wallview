const STRINGS = {
  en: {
    home: "Home",
    rooms: "Rooms",
    other_lights: "Other lights",
    blinds: "Blinds",
    on: "On",
    off: "Off",
    unavailable: "Unavailable",
    not_responding: "Not responding",
    turn_off: "Turn off",
    undo: "Undo",
    turned_off: "Turned off",
    all_lights_off: "All lights off",
    connecting: "Connecting to Home Assistant…",
    not_on_panel: "Not shown on the panel",
    hold: "Hold",
    more: "More",
    opening: "Opening",
    closing: "Closing",
    lights_on_short: "on",
    of: "of",
  },
  cs: {
    home: "Domů",
    rooms: "Místnosti",
    other_lights: "Další světla",
    blinds: "Žaluzie",
    on: "Zapnuto",
    off: "Vypnuto",
    unavailable: "Nedostupné",
    not_responding: "Nereaguje",
    turn_off: "Zhasnout",
    undo: "Vrátit",
    turned_off: "Zhasnuto",
    all_lights_off: "Vše zhasnuto",
    connecting: "Připojování k Home Assistantu…",
    not_on_panel: "Na panelu se nezobrazí",
    hold: "Podržte",
    more: "Další",
    opening: "Otevírá se",
    closing: "Zavírá se",
    lights_on_short: "svítí",
    of: "z",
  },
} as const;

export type StringKey = keyof (typeof STRINGS)["en"];
export type Language = keyof typeof STRINGS;

export const languageOf = (language: string | undefined): Language => (language?.toLowerCase().startsWith("cs") ? "cs" : "en");

export const t = (language: string | undefined, key: StringKey): string => STRINGS[languageOf(language)][key];

const LIGHTS_ON: Record<Language, Partial<Record<Intl.LDMLPluralRule, string>> & { other: string }> = {
  en: { one: "light on", other: "lights on" },
  cs: { one: "světlo svítí", few: "světla svítí", many: "světla svítí", other: "světel svítí" },
};

const pluralRules = new Map<string, Intl.PluralRules>();

export const lightsOn = (language: string | undefined, count: number): string => {
  const lang = languageOf(language);
  let rules = pluralRules.get(lang);
  if (!rules) {
    rules = new Intl.PluralRules(lang);
    pluralRules.set(lang, rules);
  }
  const forms = LIGHTS_ON[lang];
  return forms[rules.select(count)] ?? forms.other;
};
