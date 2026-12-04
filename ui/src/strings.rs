#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Language {
    English,
    Czech,
}

impl Language {
    pub const ALL: [Language; 2] = [Language::English, Language::Czech];

    pub fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Czech => "cs",
        }
    }

    pub fn from_code(code: &str) -> Option<Language> {
        Language::ALL.into_iter().find(|language| language.code() == code)
    }

    pub fn strings(self) -> &'static Strings {
        match self {
            Language::English => &ENGLISH,
            Language::Czech => &CZECH,
        }
    }
}

pub struct Strings {
    pub boot_wifi: &'static str,
    pub boot_wifi_unknown: &'static str,
    pub boot_home_assistant: &'static str,
    pub boot_dashboard: &'static str,
    pub offline_home_assistant: &'static str,
    pub offline_wifi: &'static str,
    pub offline_wifi_unknown: &'static str,
    pub offline_retrying: &'static str,
    pub weekdays: [&'static str; 7],
    pub months: [&'static str; 12],
    pub date: &'static str,
    pub info_wifi: &'static str,
    pub info_home_assistant: &'static str,
    pub info_time: &'static str,
    pub info_version: &'static str,
    pub info_address: &'static str,
    pub signal_strong: &'static str,
    pub signal_good: &'static str,
    pub signal_weak: &'static str,
    pub not_connected: &'static str,
    pub connected: &'static str,
    pub not_added: &'static str,
    pub synchronised: &'static str,
    pub not_synchronised: &'static str,
    pub update_good: &'static str,
    pub update_rolled_back: &'static str,
    pub update_failed: &'static str,
    pub no_address: &'static str,
    pub diagnosis_overheating: &'static str,
    pub diagnosis_storage: &'static str,
    pub restart_hint: &'static str,
    pub other_language: &'static str,
    pub step_labels: [&'static str; 3],
    pub step_names: [&'static str; 3],
    pub wifi_title: &'static str,
    pub wifi_body: &'static str,
    pub wifi_note: &'static str,
    pub in_range: &'static str,
    pub home_assistant_title: &'static str,
    pub home_assistant_body: &'static str,
    pub dashboard_title: &'static str,
    pub dashboard_body: &'static str,
}

pub static ENGLISH: Strings = Strings {
    boot_wifi: "Connecting to Wi-Fi {ssid}…",
    boot_wifi_unknown: "Connecting to Wi-Fi…",
    boot_home_assistant: "Connecting to Home Assistant…",
    boot_dashboard: "Opening the dashboard…",
    offline_home_assistant: "Can't reach Home Assistant",
    offline_wifi: "No Wi-Fi · {ssid}",
    offline_wifi_unknown: "No Wi-Fi",
    offline_retrying: "Trying to reconnect",
    weekdays: ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"],
    months: ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"],
    date: "{weekday}, {day} {month}",
    info_wifi: "Wi-Fi",
    info_home_assistant: "Home Assistant",
    info_time: "Time",
    info_version: "Version",
    info_address: "Address",
    signal_strong: "{ssid} · strong signal",
    signal_good: "{ssid} · good signal",
    signal_weak: "{ssid} · weak signal",
    not_connected: "not connected",
    connected: "connected",
    not_added: "not added yet",
    synchronised: "synchronised",
    not_synchronised: "not synchronised",
    update_good: "{version} · update good",
    update_rolled_back: "{version} · rolled back",
    update_failed: "{version} · update failed",
    no_address: "none",
    diagnosis_overheating: "The panel is too hot and runs slower.",
    diagnosis_storage: "Settings cannot be saved (storage problem).",
    restart_hint: "To restart the panel, switch its power off for 10 s, once.",
    other_language: "Česky",
    step_labels: ["1 · WI-FI", "2 · HOME ASSISTANT", "3 · DASHBOARD"],
    step_names: ["Wi-Fi", "Home Assistant", "Dashboard"],
    wifi_title: "Send Wi-Fi from Home Assistant",
    wifi_body: "In *Settings › Devices & services*, under *Discovered*.",
    wifi_note: "2.4 GHz Wi-Fi only",
    in_range: "In range:",
    home_assistant_title: "Add the panel in Home Assistant",
    home_assistant_body: "A second card appears (*ESPHome*). Choose *Add*.",
    dashboard_title: "Approve the kiosk sign-in",
    dashboard_body: "Under *Discovered*, choose *Kiosk sign-in for {name}* and press *Submit*.",
};

pub static CZECH: Strings = Strings {
    boot_wifi: "Připojuji se k Wi-Fi {ssid}…",
    boot_wifi_unknown: "Připojuji se k Wi-Fi…",
    boot_home_assistant: "Připojuji se k Home Assistantu…",
    boot_dashboard: "Otevírám nástěnku…",
    offline_home_assistant: "Home Assistant neodpovídá",
    offline_wifi: "Bez Wi-Fi · {ssid}",
    offline_wifi_unknown: "Bez Wi-Fi",
    offline_retrying: "Zkouším se znovu připojit",
    weekdays: ["pondělí", "úterý", "středa", "čtvrtek", "pátek", "sobota", "neděle"],
    months: ["ledna", "února", "března", "dubna", "května", "června", "července", "srpna", "září", "října", "listopadu", "prosince"],
    date: "{weekday} {day}. {month}",
    info_wifi: "Wi-Fi",
    info_home_assistant: "Home Assistant",
    info_time: "Čas",
    info_version: "Verze",
    info_address: "Adresa",
    signal_strong: "{ssid} · silný signál",
    signal_good: "{ssid} · dobrý signál",
    signal_weak: "{ssid} · slabý signál",
    not_connected: "nepřipojeno",
    connected: "připojeno",
    not_added: "zatím nepřidán",
    synchronised: "synchronizován",
    not_synchronised: "nesynchronizován",
    update_good: "{version} · aktualizace v pořádku",
    update_rolled_back: "{version} · vráceno zpět",
    update_failed: "{version} · aktualizace selhala",
    no_address: "žádná",
    diagnosis_overheating: "Panel je příliš horký a zpomaluje.",
    diagnosis_storage: "Nastavení nelze uložit (problém s úložištěm).",
    restart_hint: "Panel restartujete tak, že mu jednou na 10 s vypnete napájení.",
    other_language: "English",
    step_labels: ["1 · WI-FI", "2 · HOME ASSISTANT", "3 · NÁSTĚNKA"],
    step_names: ["Wi-Fi", "Home Assistant", "Nástěnka"],
    wifi_title: "Pošlete Wi-Fi z Home Assistantu",
    wifi_body: "V *Nastavení › Zařízení a služby*, v části *Objeveno*.",
    wifi_note: "Jen Wi-Fi 2,4 GHz",
    in_range: "V dosahu:",
    home_assistant_title: "Přidejte panel v Home Assistantu",
    home_assistant_body: "Objeví se druhá karta (*ESPHome*). Zvolte *Přidat*.",
    dashboard_title: "Schvalte přihlášení kiosku",
    dashboard_body: "V části *Objeveno* zvolte *Kiosk sign-in for {name}* a stiskněte *Odeslat*.",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip() {
        for language in Language::ALL {
            assert_eq!(Language::from_code(language.code()), Some(language));
        }
        assert_eq!(Language::from_code("de"), None);
    }
}
