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
    pub twelve_hour: bool,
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
    pub restart_hint_compact: &'static str,
    pub other_language: &'static str,
    pub step_labels: [&'static str; 3],
    pub step_names: [&'static str; 3],
    pub wifi_title: &'static str,
    pub wifi_body: &'static str,
    pub wifi_note: &'static str,
    pub in_range: &'static str,
    pub in_range_more_few: &'static str,
    pub in_range_more_many: &'static str,
    pub in_range_count_one: &'static str,
    pub in_range_count_few: &'static str,
    pub in_range_count_many: &'static str,
    pub home_assistant_title: &'static str,
    pub home_assistant_body: &'static str,
    pub dashboard_title: &'static str,
    pub dashboard_body: &'static str,
    pub signed_out_waiting: &'static str,
    pub signed_out_title: &'static str,
    pub signed_out_body: &'static str,
    pub dashboard_problem_title: &'static str,
    pub dashboard_problem_page: &'static str,
    pub dashboard_problem_no_answer: &'static str,
    pub dashboard_problem_browser: &'static str,
    pub dashboard_problem_certificate: &'static str,
}

impl Strings {
    pub fn in_range_more(&self, count: usize) -> &'static str {
        if count < 5 {
            self.in_range_more_few
        } else {
            self.in_range_more_many
        }
    }

    pub fn in_range_count(&self, count: usize) -> &'static str {
        match count {
            1 => self.in_range_count_one,
            2..=4 => self.in_range_count_few,
            _ => self.in_range_count_many,
        }
    }
}

pub static ENGLISH: Strings = Strings {
    boot_wifi: "Connecting to Wi-Fi {ssid}…",
    boot_wifi_unknown: "Connecting to Wi-Fi…",
    boot_home_assistant: "Connecting to Home\u{a0}Assistant…",
    boot_dashboard: "Opening the dashboard…",
    offline_home_assistant: "Can’t reach Home\u{a0}Assistant",
    offline_wifi: "No Wi-Fi · {ssid}",
    offline_wifi_unknown: "No Wi-Fi",
    offline_retrying: "Trying to reconnect",
    weekdays: ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"],
    months: ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"],
    date: "{weekday}, {day}\u{a0}{month}",
    twelve_hour: true,
    info_wifi: "Wi-Fi",
    info_home_assistant: "Home\u{a0}Assistant",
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
    restart_hint: "To restart the panel, switch its power off for 10\u{a0}s, once.",
    restart_hint_compact: "Restart: power off for 10\u{a0}s, once.",
    other_language: "Česky",
    step_labels: ["1 · WI-FI", "2 · HOME\u{a0}ASSISTANT", "3 · DASHBOARD"],
    step_names: ["Wi-Fi", "Home\u{a0}Assistant", "Dashboard"],
    wifi_title: "Send Wi-Fi from Home\u{a0}Assistant",
    wifi_body: "In *Settings › Devices & services*, under *Discovered*.",
    wifi_note: "2.4\u{a0}GHz Wi-Fi only",
    in_range: "In range:",
    in_range_more_few: "+{count}\u{a0}more",
    in_range_more_many: "+{count}\u{a0}more",
    in_range_count_one: "{count}\u{a0}network",
    in_range_count_few: "{count}\u{a0}networks",
    in_range_count_many: "{count}\u{a0}networks",
    home_assistant_title: "Add the panel in Home\u{a0}Assistant",
    home_assistant_body: "A second card appears (*ESPHome*). Choose *Add*.",
    dashboard_title: "Approve the kiosk sign-in",
    dashboard_body: "Under *Discovered*, choose *Kiosk sign-in for {name}* and press *Submit*.",
    signed_out_waiting: "Signing in to Home\u{a0}Assistant again…",
    signed_out_title: "Signed out of Home\u{a0}Assistant",
    signed_out_body: "Press *Sign\u{a0}in\u{a0}again* on the panel’s page in Home\u{a0}Assistant.",
    dashboard_problem_title: "Dashboard not loading",
    dashboard_problem_page:
        "Home\u{a0}Assistant answers, but the dashboard fails to load. Check *Dashboard\u{a0}URL* on the panel’s page in Home\u{a0}Assistant.",
    dashboard_problem_no_answer: "Home\u{a0}Assistant isn’t responding yet. Trying to reconnect.",
    dashboard_problem_browser: "The panel’s browser won’t start. Trying again.",
    dashboard_problem_certificate: "Home\u{a0}Assistant’s certificate is not trusted. Use an address starting with http:// or a trusted certificate.",
};

pub static CZECH: Strings = Strings {
    boot_wifi: "Připojuji se k\u{a0}Wi-Fi {ssid}…",
    boot_wifi_unknown: "Připojuji se k\u{a0}Wi-Fi…",
    boot_home_assistant: "Připojuji se k\u{a0}Home\u{a0}Assistantu…",
    boot_dashboard: "Otevírám nástěnku…",
    offline_home_assistant: "Home\u{a0}Assistant neodpovídá",
    offline_wifi: "Bez Wi-Fi · {ssid}",
    offline_wifi_unknown: "Bez Wi-Fi",
    offline_retrying: "Zkouším se znovu připojit",
    weekdays: ["pondělí", "úterý", "středa", "čtvrtek", "pátek", "sobota", "neděle"],
    months: ["ledna", "února", "března", "dubna", "května", "června", "července", "srpna", "září", "října", "listopadu", "prosince"],
    date: "{weekday} {day}.\u{a0}{month}",
    twelve_hour: false,
    info_wifi: "Wi-Fi",
    info_home_assistant: "Home\u{a0}Assistant",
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
    update_good: "{version} · aktualizováno",
    update_rolled_back: "{version} · vráceno zpět",
    update_failed: "{version} · aktualizace selhala",
    no_address: "žádná",
    diagnosis_overheating: "Panel je příliš horký a\u{a0}zpomaluje.",
    diagnosis_storage: "Nastavení nelze uložit (problém s\u{a0}úložištěm).",
    restart_hint: "Panel restartujete tak, že mu jednou na 10\u{a0}s vypnete napájení.",
    restart_hint_compact: "Restart: jednou vypněte napájení na 10\u{a0}s.",
    other_language: "English",
    step_labels: ["1 · WI-FI", "2 · HOME\u{a0}ASSISTANT", "3 · NÁSTĚNKA"],
    step_names: ["Wi-Fi", "Home\u{a0}Assistant", "Nástěnka"],
    wifi_title: "Pošlete Wi-Fi z\u{a0}Home\u{a0}Assistantu",
    wifi_body: "V\u{a0}*Nastavení › Zařízení a\u{a0}služby*, v\u{a0}části *Objeveno*.",
    wifi_note: "Jen Wi-Fi 2,4\u{a0}GHz",
    in_range: "V\u{a0}dosahu:",
    in_range_more_few: "+{count}\u{a0}další",
    in_range_more_many: "+{count}\u{a0}dalších",
    in_range_count_one: "{count}\u{a0}síť",
    in_range_count_few: "{count}\u{a0}sítě",
    in_range_count_many: "{count}\u{a0}sítí",
    home_assistant_title: "Přidejte panel v\u{a0}Home\u{a0}Assistantu",
    home_assistant_body: "Objeví se druhá karta (*ESPHome*). Zvolte *Přidat*.",
    dashboard_title: "Schvalte přihlášení kiosku",
    dashboard_body: "V\u{a0}části *Objeveno* zvolte *Přihlášení kiosku {name}* a\u{a0}stiskněte *Odeslat*.",
    signed_out_waiting: "Znovu se přihlašuji k\u{a0}Home\u{a0}Assistantu…",
    signed_out_title: "Odhlášeno z\u{a0}Home\u{a0}Assistantu",
    signed_out_body: "Na stránce panelu v\u{a0}Home\u{a0}Assistantu stiskněte tlačítko *Sign\u{a0}in\u{a0}again*.",
    dashboard_problem_title: "Nástěnka se nenačítá",
    dashboard_problem_page: "Home\u{a0}Assistant odpovídá, ale nástěnka se nenačte. Zkontrolujte nastavení *Dashboard\u{a0}URL* na stránce panelu v\u{a0}Home\u{a0}Assistantu.",
    dashboard_problem_no_answer: "Home\u{a0}Assistant zatím neodpovídá. Zkouším se znovu připojit.",
    dashboard_problem_browser: "Prohlížeč panelu se nedaří spustit. Zkouším to znovu.",
    dashboard_problem_certificate: "Certifikát Home\u{a0}Assistantu není důvěryhodný. Použijte adresu začínající http:// nebo důvěryhodný certifikát.",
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

    fn texts(strings: &Strings) -> Vec<&'static str> {
        let mut texts = vec![
            strings.boot_wifi,
            strings.boot_wifi_unknown,
            strings.boot_home_assistant,
            strings.boot_dashboard,
            strings.offline_home_assistant,
            strings.offline_wifi,
            strings.offline_wifi_unknown,
            strings.offline_retrying,
            strings.date,
            strings.info_wifi,
            strings.info_home_assistant,
            strings.info_time,
            strings.info_version,
            strings.info_address,
            strings.signal_strong,
            strings.signal_good,
            strings.signal_weak,
            strings.not_connected,
            strings.connected,
            strings.not_added,
            strings.synchronised,
            strings.not_synchronised,
            strings.update_good,
            strings.update_rolled_back,
            strings.update_failed,
            strings.no_address,
            strings.diagnosis_overheating,
            strings.diagnosis_storage,
            strings.restart_hint,
            strings.restart_hint_compact,
            strings.other_language,
            strings.wifi_title,
            strings.wifi_body,
            strings.wifi_note,
            strings.in_range,
            strings.in_range_more_few,
            strings.in_range_more_many,
            strings.in_range_count_one,
            strings.in_range_count_few,
            strings.in_range_count_many,
            strings.home_assistant_title,
            strings.home_assistant_body,
            strings.dashboard_title,
            strings.dashboard_body,
            strings.signed_out_waiting,
            strings.signed_out_title,
            strings.signed_out_body,
            strings.dashboard_problem_title,
            strings.dashboard_problem_page,
            strings.dashboard_problem_no_answer,
            strings.dashboard_problem_browser,
            strings.dashboard_problem_certificate,
        ];
        texts.extend(strings.weekdays);
        texts.extend(strings.months);
        texts.extend(strings.step_labels);
        texts.extend(strings.step_names);
        texts
    }

    #[test]
    fn names_units_and_czech_one_letter_words_never_end_a_line() {
        const UNITS: [&str; 13] =
            ["s", "GHz", "%", "°C", "{month}", "more", "další", "dalších", "network", "networks", "síť", "sítě", "sítí"];
        for language in Language::ALL {
            for text in texts(language.strings()) {
                let words: Vec<&str> = text.split(' ').collect();
                for pair in words.windows(2) {
                    let left = pair[0].trim_matches(['*', '(', '„', '“']).trim_end_matches(['.', ',']);
                    let right = pair[1].trim_matches(['*', '(', '„', '“']).trim_end_matches(['.', ',', '…']);
                    let last = left.rsplit('\u{a0}').next().unwrap_or(left);
                    assert!(!(last.ends_with("Home") && right.starts_with("Assistant")), "{text}");
                    assert!(!(last.ends_with("HOME") && right.starts_with("ASSISTANT")), "{text}");
                    let number = last.chars().last().is_some_and(|end| end.is_ascii_digit() || end == '}');
                    assert!(!(number && UNITS.contains(&right)), "{text}");
                    if language == Language::Czech {
                        let unit = left
                            .strip_suffix(last)
                            .is_some_and(|before| before.trim_end_matches('\u{a0}').ends_with(|end: char| end.is_ascii_digit()));
                        assert!(unit || !(last.chars().count() == 1 && last.chars().all(char::is_alphabetic)), "{text}");
                    }
                }
                assert!(!text.contains('\''), "{text}");
                assert!(!text.contains("..."), "{text}");
            }
        }
    }
}
