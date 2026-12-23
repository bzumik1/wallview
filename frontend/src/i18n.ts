const LANGUAGES = { en: 0, cs: 1, fr: 2, es: 3 } as const;

export type Language = keyof typeof LANGUAGES;

const STRINGS = {
  light: ["Lights", "Světla", "Éclairage", "Luces"],
  cover: ["Blinds", "Žaluzie", "Stores", "Persianas"],
  climate: ["Climate", "Klima", "Climat", "Clima"],
  house: ["Whole house", "Celý dům", "Toute la maison", "Toda la casa"],
  home: ["Home", "Domů", "Maison", "Inicio"],
  rooms: ["Rooms", "Místnosti", "Pièces", "Habitaciones"],
  other_lights: ["Other lights", "Další světla", "Autres lumières", "Otras luces"],
  blinds: ["Blinds", "Žaluzie", "Stores", "Persianas"],
  on: ["On", "Zapnuto", "Allumé", "Encendido"],
  off: ["Off", "Vypnuto", "Éteint", "Apagado"],
  unavailable: ["Unavailable", "Nedostupné", "Indisponible", "No disponible"],
  not_responding: ["Not responding", "Nereaguje", "Ne répond pas", "No responde"],
  turn_off: ["Turn off", "Zhasnout", "Éteindre", "Apagar"],
  undo: ["Undo", "Vrátit", "Annuler", "Deshacer"],
  turned_off: ["Turned off", "Zhasnuto", "Éteint", "Apagadas"],
  all_lights_off: ["All lights off", "Vše zhasnuto", "Tout est éteint", "Todo apagado"],
  connecting: ["Connecting to Home Assistant…", "Připojování k Home Assistantu…", "Connexion à Home Assistant…", "Conectando con Home Assistant…"],
  not_on_panel: ["Not shown on the panel", "Na panelu se nezobrazí", "Non affiché sur le panneau", "No se muestra en el panel"],
  hold: ["Hold", "Podržte", "Maintenir", "Mantén"],
  more: ["More", "Další", "Plus", "Más"],
  opening: ["Opening", "Otevírá se", "Ouverture", "Abriendo"],
  closing: ["Closing", "Zavírá se", "Fermeture", "Cerrando"],
  lights_on_short: ["on", "svítí", "allumées", "encendidas"],
  tile_on: ["on", "svítí", "", ""],
  of: ["of", "z", "sur", "de"],
  done: ["Done", "Spuštěno", "Lancé", "Hecho"],
  load_failed: ["The dashboard could not be loaded. Retrying…", "Dashboard se nepodařilo načíst. Zkouším znovu…", "Le tableau de bord n'a pas pu être chargé. Nouvel essai…", "No se pudo cargar el panel de control. Reintentando…"],
  connecting_short: ["Connecting…", "Připojování…", "Connexion…", "Conectando…"],
  open_count: ["Open", "Otevřeno", "Ouvert", "Abierto"],
  to_home_assistant: ["to Home Assistant", "k Home Assistantu", "à Home Assistant", "con Home Assistant"],
  brightness: ["Brightness", "Jas", "Luminosité", "Brillo"],
  warm: ["Warm", "Teplá", "Chaud", "Cálida"],
  neutral: ["Neutral", "Neutrální", "Neutre", "Neutra"],
  cool: ["Cool", "Studená", "Froid", "Fría"],
  open_action: ["Open", "Otevřít", "Ouvrir", "Abrir"],
  close_action: ["Close", "Zavřít", "Fermer", "Cerrar"],
  tilt: ["Slats", "Lamely", "Lames", "Lamas"],
  target: ["Target", "Cíl", "Consigne", "Objetivo"],
  now: ["Now", "Teď", "Actuel", "Ahora"],
  modes: ["Modes", "Režimy", "Modes", "Modos"],
  lock: ["Lock", "Zamknout", "Verrouiller", "Bloquear"],
  unlock: ["Unlock", "Odemknout", "Déverrouiller", "Desbloquear"],
  closed_all: ["Closed", "Zavřeno", "Fermé", "Cerrado"],
  locking: ["Locking…", "Zamyká se…", "Verrouillage…", "Bloqueando…"],
  unlocking: ["Unlocking…", "Odemyká se…", "Déverrouillage…", "Desbloqueando…"],
  mode_off: ["Off", "Vypnuto", "Arrêt", "Apagado"],
  mode_heat: ["Heat", "Topení", "Chauffage", "Calor"],
  mode_cool: ["Cool", "Chlazení", "Clim", "Frío"],
  mode_heat_cool: ["Heat/Cool", "Top./Chl.", "Chaud/Fr.", "Calor/Frío"],
  mode_auto: ["Auto", "Auto", "Auto", "Auto"],
  mode_dry: ["Dry", "Sušení", "Déshum.", "Seco"],
  mode_fan_only: ["Fan", "Větrání", "Ventil.", "Ventilar"],
  colour: ["Colour", "Barva", "Couleur", "Color"],
  white: ["White", "Bílá", "Blanc", "Blanco"],
  pastel: ["Pastel", "Pastelová", "Pastel", "Pastel"],
  vivid: ["Vivid", "Sytá", "Vif", "Vivo"],
  effect: ["Effect", "Efekt", "Effet", "Efecto"],
} satisfies Record<string, [en: string, cs: string, fr: string, es: string]>;

export type StringKey = keyof typeof STRINGS;

export const languageOf = (language: string | undefined): Language => {
  const lang = language?.toLowerCase() ?? "";
  if (lang.startsWith("cs")) return "cs";
  if (lang.startsWith("fr")) return "fr";
  if (lang.startsWith("es")) return "es";
  return "en";
};

export const t = (language: string | undefined, key: StringKey): string => STRINGS[key]?.[LANGUAGES[languageOf(language)]];

const FRENCH_LIGHTS = { one: "lumière", other: "lumières" };

type Plurals = Record<Language, Partial<Record<Intl.LDMLPluralRule, string>> & { other: string }>;

const LIGHTS_ON: Plurals = {
  en: { one: "light on", other: "lights on" },
  cs: { one: "světlo svítí", few: "světla svítí", many: "světla svítí", other: "světel svítí" },
  fr: FRENCH_LIGHTS,
  es: { one: "luz encendida", other: "luces encendidas" },
};

const pluralRules = new Map<string, Intl.PluralRules>();

const LIGHTS: Plurals = {
  en: { one: "light", other: "lights" },
  cs: { one: "světlo", few: "světla", many: "světla", other: "světel" },
  fr: FRENCH_LIGHTS,
  es: { one: "luz", other: "luces" },
};

const plural = (language: string | undefined, count: number, table: Plurals): string => {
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
