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
    done: "Done",
    load_failed: "The dashboard could not be loaded. Retrying…",
    connecting_short: "Connecting…",
    open_count: "Open",
    to_home_assistant: "to Home Assistant",
    brightness: "Brightness",
    warm: "Warm",
    neutral: "Neutral",
    cool: "Cool",
    open_action: "Open",
    close_action: "Close",
    tilt: "Slats",
    target: "Target",
    now: "Now",
    modes: "Modes",
    lock: "Lock",
    unlock: "Unlock",
    closed_all: "Closed",
    locking: "Locking…",
    unlocking: "Unlocking…",
    mode_off: "Off",
    mode_heat: "Heat",
    mode_cool: "Cool",
    mode_heat_cool: "Heat/Cool",
    mode_auto: "Auto",
    mode_dry: "Dry",
    mode_fan_only: "Fan",
    colour: "Colour",
    white: "White",
    pastel: "Pastel",
    vivid: "Vivid",
    effect: "Effect",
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
    done: "Spuštěno",
    load_failed: "Dashboard se nepodařilo načíst. Zkouším znovu…",
    connecting_short: "Připojování…",
    open_count: "Otevřeno",
    to_home_assistant: "k Home Assistantu",
    brightness: "Jas",
    warm: "Teplá",
    neutral: "Neutrální",
    cool: "Studená",
    open_action: "Otevřít",
    close_action: "Zavřít",
    tilt: "Lamely",
    target: "Cíl",
    now: "Teď",
    modes: "Režimy",
    lock: "Zamknout",
    unlock: "Odemknout",
    closed_all: "Zavřeno",
    locking: "Zamyká se…",
    unlocking: "Odemyká se…",
    mode_off: "Vypnuto",
    mode_heat: "Topení",
    mode_cool: "Chlazení",
    mode_heat_cool: "Top./Chl.",
    mode_auto: "Auto",
    mode_dry: "Sušení",
    mode_fan_only: "Větrání",
    colour: "Barva",
    white: "Bílá",
    pastel: "Pastelová",
    vivid: "Sytá",
    effect: "Efekt",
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

const LIGHTS: Record<Language, Partial<Record<Intl.LDMLPluralRule, string>> & { other: string }> = {
  en: { one: "light", other: "lights" },
  cs: { one: "světlo", few: "světla", many: "světla", other: "světel" },
};

const plural = (language: string | undefined, count: number, table: typeof LIGHTS): string => {
  const lang = languageOf(language);
  let rules = pluralRules.get(lang);
  if (!rules) {
    rules = new Intl.PluralRules(lang);
    pluralRules.set(lang, rules);
  }
  const forms = table[lang];
  return forms[rules.select(count)] ?? forms.other;
};

export const lightsOn = (language: string | undefined, count: number): string => plural(language, count, LIGHTS_ON);

export const lights = (language: string | undefined, count: number): string => `${count} ${plural(language, count, LIGHTS)}`;
