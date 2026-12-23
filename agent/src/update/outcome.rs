use super::channel::Hold;

pub const DETAIL_LIMIT: usize = 254;
const TRIAL_FAILED_HOLD: &str = "it failed its trial on this panel";
const LEFT_HOLD: &str = "it was left with Previous version";
const SWITCHED: &str = "switched to the other slot after repeated failed starts";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    A,
    B,
}

impl Slot {
    pub fn letter(self) -> &'static str {
        match self {
            Slot::A => "A",
            Slot::B => "B",
        }
    }

    pub fn other(self) -> Slot {
        match self {
            Slot::A => Slot::B,
            Slot::B => Slot::A,
        }
    }

    pub fn parse(text: &str) -> Option<Slot> {
        match text {
            "A" => Some(Slot::A),
            "B" => Some(Slot::B),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlotState {
    pub status: String,
    pub reason: String,
    pub version: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub booted: Option<Slot>,
    pub valid: bool,
    pub copy_fault: Option<String>,
    pub primary: Option<Slot>,
    pub switched_by_golden: Option<bool>,
    pub a: SlotState,
    pub b: SlotState,
}

impl Status {
    pub fn parse(text: &str) -> Status {
        let mut status = Status::default();
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let value = value.trim();
            match key {
                "booted" => status.booted = Slot::parse(value),
                "record" => status.valid = value == "valid",
                "record_copy_0" | "record_copy_1" if matches!(value, "read-error" | "unknown-format") => {
                    let copy = if key == "record_copy_0" { 0 } else { 1 };
                    let fault = if value == "read-error" { "cannot be read" } else { "has an unknown format" };
                    status.copy_fault = Some(format!("A/B state copy {copy} {fault}. Operator recovery required."));
                }
                "primary" => status.primary = Slot::parse(value),
                "switched_by_golden" => status.switched_by_golden = match value {
                    "0" => Some(false),
                    "1" => Some(true),
                    _ => None,
                },
                "slot_a_status" => status.a.status = value.into(),
                "slot_a_reason" => status.a.reason = value.into(),
                "slot_a_version" => status.a.version = value.into(),
                "slot_b_status" => status.b.status = value.into(),
                "slot_b_reason" => status.b.reason = value.into(),
                "slot_b_version" => status.b.version = value.into(),
                _ => {}
            }
        }
        status.valid &= status.copy_fault.is_none();
        status
    }

    pub fn slot(&self, slot: Slot) -> &SlotState {
        match slot {
            Slot::A => &self.a,
            Slot::B => &self.b,
        }
    }

    pub fn ready_for_change(&self) -> Result<Slot, String> {
        if let Some(reason) = &self.copy_fault {
            return Err(reason.clone());
        }
        if !self.valid {
            return Err("the A/B state record is not valid".into());
        }
        let booted = self.booted.ok_or("the running system was not started from an A/B slot")?;
        match self.slot(booted).status.as_str() {
            "good" => {}
            "trial" => return Err("the running version is still on trial".into()),
            status => return Err(format!("the running slot {} is {status}", booted.letter())),
        }
        if self.primary != Some(booted) {
            return Err("a written update waits for its restart".into());
        }
        Ok(booted)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Downloading,
    Installing,
    Verifying,
    Good,
    RolledBack,
    Failed,
    Refused,
    Unknown,
}

impl Phase {
    const ALL: [Phase; 9] =
        [Phase::Idle, Phase::Downloading, Phase::Installing, Phase::Verifying, Phase::Good, Phase::RolledBack, Phase::Failed, Phase::Refused, Phase::Unknown];

    pub fn text(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Downloading => "downloading",
            Phase::Installing => "installing",
            Phase::Verifying => "verifying",
            Phase::Good => "good",
            Phase::RolledBack => "rolled back",
            Phase::Failed => "failed",
            Phase::Refused => "refused",
            Phase::Unknown => "unknown",
        }
    }

    fn from_text(text: &str) -> Option<Phase> {
        Phase::ALL.into_iter().find(|phase| phase.text() == text)
    }

    pub fn final_result(self) -> bool {
        matches!(self, Phase::Good | Phase::RolledBack | Phase::Failed | Phase::Refused)
    }

    pub fn unsuccessful(self) -> bool {
        matches!(self, Phase::RolledBack | Phase::Failed | Phase::Refused)
    }
}

fn field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines().filter_map(|line| line.split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| value.trim())
}

pub fn one_line(text: &str) -> String {
    let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut end = line.len().min(DETAIL_LIMIT);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    line[..end].to_string()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub result: Phase,
    pub version: String,
    pub reason: String,
    pub id: String,
    pub stored: bool,
    pub hold: Option<Hold>,
    pub switched: Option<Slot>,
}

impl Outcome {
    pub fn for_pending(text: &str, pending: Option<&Pending>) -> Option<Option<Outcome>> {
        let ids: Vec<_> = text.lines().filter_map(|line| line.strip_prefix("id=")).map(str::trim).collect();
        if let (Some(record), [id]) = (pending, ids.as_slice()) {
            if id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) && *id != record.id {
                return Some(None);
            }
        }
        Self::parse(text).map(Some)
    }

    pub fn parse(text: &str) -> Option<Outcome> {
        for name in ["id=", "hold_version=", "hold_reason=", "switched="] {
            if text.lines().filter(|line| line.starts_with(name)).nth(1).is_some() {
                return None;
            }
        }
        let hold = match (field(text, "hold_version"), field(text, "hold_reason")) {
            (None, None) => None,
            (Some(version), Some(reason)) if !version.is_empty() && !reason.is_empty() => Some(Hold { version: version.into(), reason: reason.into() }),
            _ => return None,
        };
        let switched = match field(text, "switched") {
            Some(value) => Some(Slot::parse(value)?),
            None => None,
        };
        let result = Phase::from_text(field(text, "result")?).filter(|phase| phase.final_result())?;
        let id = field(text, "id").filter(|id| !id.is_empty())?;
        Some(Outcome {
            result,
            version: field(text, "version").unwrap_or_default().into(),
            reason: field(text, "reason").unwrap_or_default().into(),
            id: id.into(),
            stored: true,
            hold,
            switched,
        })
    }

    pub fn format(&self) -> String {
        let mut text = format!("result={}\nversion={}\nreason={}\nid={}\n", self.result.text(), self.version, one_line(&self.reason), self.id);
        if let Some(hold) = &self.hold {
            text.push_str(&format!("hold_version={}\nhold_reason={}\n", hold.version, one_line(&hold.reason)));
        }
        if let Some(slot) = self.switched {
            text.push_str(&format!("switched={}\n", slot.letter()));
        }
        text
    }

    pub fn detail(&self) -> String {
        if !self.reason.is_empty() {
            return one_line(&self.reason);
        }
        match self.result {
            Phase::Good => one_line(&format!("{} runs and is marked good", self.version)),
            _ => String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Install,
    Previous,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pending {
    pub kind: Kind,
    pub version: String,
    pub from: String,
    pub slot: Slot,
    pub id: String,
    pub boot: String,
    pub requested: Option<u64>,
}

impl Pending {
    pub fn parse(text: &str) -> Option<Pending> {
        let kind = match field(text, "kind")? {
            "install" => Kind::Install,
            "previous" => Kind::Previous,
            _ => return None,
        };
        Some(Pending {
            kind,
            version: field(text, "version").filter(|version| !version.is_empty())?.into(),
            from: field(text, "from").unwrap_or_default().into(),
            slot: Slot::parse(field(text, "slot")?)?,
            id: field(text, "id").filter(|id| !id.is_empty())?.into(),
            boot: field(text, "boot").unwrap_or_default().into(),
            requested: field(text, "requested").and_then(|value| value.parse().ok()),
        })
    }

    pub fn format(&self) -> String {
        let kind = match self.kind {
            Kind::Install => "install",
            Kind::Previous => "previous",
        };
        let mut text = format!("kind={kind}\nversion={}\nfrom={}\nslot={}\nid={}\nboot={}\n", self.version, self.from, self.slot.letter(), self.id, self.boot);
        if let Some(requested) = self.requested {
            text.push_str(&format!("requested={requested}\n"));
        }
        text
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    pub result: Phase,
    pub version: String,
    pub reason: String,
    pub hold: Option<Hold>,
    pub switched: Option<Slot>,
    pub id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Resolution {
    Nothing,
    Verifying(String),
    Waiting(String),
    Unknown(String),
    Finished(Finished),
}

fn switched(status: &Status, booted: Slot, running: &str) -> Finished {
    let left = &status.slot(booted.other()).version;
    Finished {
        result: Phase::RolledBack,
        version: if left.is_empty() { running.into() } else { left.clone() },
        reason: SWITCHED.into(),
        hold: None,
        switched: Some(booted),
        id: None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InstallState {
    Writing,
    IdleOnInstallBoot,
    Idle,
}

pub fn resolve(status: Option<&Status>, pending: Option<&Pending>, reported_switch: Option<Slot>, running: &str, install: InstallState) -> Resolution {
    if let Some(record) = pending.filter(|_| install == InstallState::Writing) {
        return Resolution::Unknown(format!("the update to {} has not finished writing slot {}", record.version, record.slot.letter()));
    }
    if let Some(reason) = status.and_then(|status| status.copy_fault.as_ref()) {
        return Resolution::Unknown(reason.clone());
    }
    let unreadable = |reason: &str| if pending.is_some() { Resolution::Unknown(reason.into()) } else { Resolution::Nothing };
    let Some(status) = status.filter(|status| status.valid) else {
        return unreadable("the A/B state record cannot be read");
    };
    let Some(booted) = status.booted else {
        return unreadable("the running system was not started from an A/B slot");
    };
    let current = status.slot(booted);
    if current.status == "trial" {
        return Resolution::Verifying(running.into());
    }
    let Some(pending) = pending else {
        if status.switched_by_golden == Some(true) && reported_switch != Some(booted) {
            return Resolution::Finished(switched(status, booted, running));
        }
        return Resolution::Nothing;
    };
    let target = status.slot(pending.slot);
    let letter = pending.slot.letter();
    let version = pending.version.clone();
    let marker = (status.switched_by_golden == Some(true)).then_some(booted);
    let finish = |result: Phase, reason: String, hold: Option<Hold>| {
        Resolution::Finished(Finished { result, version: version.clone(), reason, hold, switched: marker, id: Some(pending.id.clone()) })
    };
    if booted == pending.slot {
        if current.status == "good" && current.version == pending.version {
            let hold = (pending.kind == Kind::Previous && !pending.from.is_empty()).then(|| Hold { version: pending.from.clone(), reason: LEFT_HOLD.into() });
            return finish(Phase::Good, String::new(), hold);
        }
        return finish(Phase::Failed, format!("the update to {version} was interrupted before slot {letter} was written"), None);
    }
    if status.primary == Some(pending.slot) && target.status == "trial" {
        return Resolution::Waiting(version);
    }
    if target.status == "installing" {
        return finish(Phase::Failed, format!("the update to {version} was interrupted while slot {letter} was written"), None);
    }
    match (target.status.as_str(), target.reason.as_str()) {
        ("bad", "trial-failed") if pending.kind == Kind::Install && install == InstallState::IdleOnInstallBoot => {
            finish(Phase::Failed, format!("the trial failure in slot {letter} predates this install of {version}"), None)
        }
        ("bad", "trial-failed") if pending.kind == Kind::Install && target.version != version => {
            finish(Phase::Failed, format!("the trial failure in slot {letter} does not identify {version}"), None)
        }
        ("bad", "trial-failed") => {
            let hold = (pending.kind == Kind::Install).then(|| Hold { version: version.clone(), reason: TRIAL_FAILED_HOLD.into() });
            finish(Phase::RolledBack, format!("{version} failed its trial on this panel; {running} runs again"), hold)
        }
        ("bad", reason) => finish(Phase::Failed, format!("the update to {version} was interrupted ({})", reason.replace('-', " ")), None),
        _ if status.switched_by_golden == Some(true) => Resolution::Finished(Finished { id: Some(pending.id.clone()), ..switched(status, booted, running) }),
        (state, _) => finish(Phase::Failed, format!("{version} did not start; slot {letter} is {state}"), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(booted: &str, primary: &str, a: (&str, &str, &str), b: (&str, &str, &str), switched: bool) -> Status {
        Status::parse(&format!(
            "booted={booted}\nrecord=valid\nprimary={primary}\nswitched_by_golden={}\nslot_a_status={}\nslot_a_reason={}\nslot_a_version={}\nslot_b_status={}\nslot_b_reason={}\nslot_b_version={}\ntries=0\n",
            u8::from(switched),
            a.0,
            a.1,
            a.2,
            b.0,
            b.1,
            b.2
        ))
    }

    fn pending(kind: Kind, version: &str, from: &str, slot: Slot) -> Pending {
        Pending { kind, version: version.into(), from: from.into(), slot, id: "00000000000000aa".into(), boot: "0123abcd".into(), requested: Some(123) }
    }

    fn finished(resolution: Resolution) -> Finished {
        match resolution {
            Resolution::Finished(finished) => finished,
            other => panic!("not finished: {other:?}"),
        }
    }

    #[test]
    fn reads_the_state_tool_status() {
        let parsed = status("B", "B", ("good", "none", "2026.12.0"), ("trial", "none", "2026.12.1"), false);
        assert_eq!(parsed.booted, Some(Slot::B));
        assert!(parsed.valid);
        assert_eq!(parsed.slot(Slot::A).version, "2026.12.0");
        assert_eq!(parsed.slot(Slot::B).status, "trial");
        let invalid = Status::parse("booted=A\nrecord=invalid\ntries=0\n");
        assert!(!invalid.valid);
        assert_eq!(Status::parse("record=valid\n").switched_by_golden, None);
        assert_eq!(Status::parse("record=valid\nswitched_by_golden=?\n").switched_by_golden, None);
        assert_eq!(Status::parse("booted=none\n").booted, None);
    }

    #[test]
    fn a_copy_fault_blocks_changes_and_surfaces_even_without_a_pending_update() {
        let update = pending(Kind::Install, "2026.12.0", "", Slot::A);
        for (fault, detail) in [("record_copy_0=read-error", "copy 0 cannot be read"), ("record_copy_1=unknown-format", "copy 1 has an unknown format")] {
            let status = Status::parse(&format!("{fault}\nrecord=valid\nbooted=A\nprimary=A\nslot_a_status=good\n"));
            assert!(!status.valid);
            let reason = status.ready_for_change().unwrap_err();
            assert!(reason.contains(detail));
            assert_eq!(resolve(Some(&status), Some(&update), None, "", InstallState::Idle), Resolution::Unknown(reason.clone()));
            assert_eq!(resolve(Some(&status), None, None, "", InstallState::Idle), Resolution::Unknown(reason));
        }
        assert!(Status::parse("record=valid\nrecord_copy_0=invalid\nrecord_copy_1=valid\n").valid);
    }

    #[test]
    fn writing_defers_copy_faults_until_idle_and_faults_block_trial_inference() {
        let update = pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B);
        for a in ["valid", "read-error", "unknown-format"] {
            for b in ["valid", "read-error", "unknown-format"] {
                if a == "valid" && b == "valid" {
                    continue;
                }
                let record = if a == "valid" || b == "valid" { "valid" } else { "invalid" };
                for (flag, expected) in [("", None), ("switched_by_golden=0", Some(false)), ("switched_by_golden=1", Some(true)), ("switched_by_golden=?", None)] {
                    let state = Status::parse(&format!(
                        "record_copy_0={a}\nrecord_copy_1={b}\nrecord={record}\nbooted=A\nprimary=A\nslot_a_status=good\nslot_b_status=bad\nslot_b_reason=trial-failed\nslot_b_version=2026.12.1\n{flag}\n"
                    ));
                    assert_eq!(state.switched_by_golden, expected);
                    assert!(!state.valid);
                    let reason = state.ready_for_change().unwrap_err();
                    assert!(reason.contains("Operator recovery"));
                    let writing = resolve(Some(&state), Some(&update), None, "", InstallState::Writing);
                    assert!(matches!(writing, Resolution::Unknown(message) if message.contains("has not finished writing")));
                    for idle in [InstallState::IdleOnInstallBoot, InstallState::Idle] {
                        for pending in [Some(&update), None] {
                            assert_eq!(resolve(Some(&state), pending, None, "", idle), Resolution::Unknown(reason.clone()));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_change_needs_a_good_running_slot_that_is_the_primary() {
        assert_eq!(status("A", "A", ("good", "none", "2026.12.0"), ("bad", "none", ""), false).ready_for_change(), Ok(Slot::A));
        assert!(status("A", "A", ("trial", "none", "2026.12.0"), ("good", "none", ""), false).ready_for_change().unwrap_err().contains("trial"));
        assert!(status("A", "B", ("good", "none", "2026.12.0"), ("trial", "none", ""), false).ready_for_change().unwrap_err().contains("restart"));
        assert!(Status::parse("booted=A\nrecord=invalid\n").ready_for_change().is_err());
    }

    #[test]
    fn records_survive_a_round_trip() {
        let outcome = Outcome {
            result: Phase::RolledBack,
            version: "2026.12.1".into(),
            reason: "it\nfailed".into(),
            id: "0123abcd".into(),
            stored: false,
            hold: Some(Hold { version: "2026.12.1".into(), reason: "trial".into() }),
            switched: Some(Slot::A),
        };
        let parsed = Outcome::parse(&outcome.format()).unwrap();
        assert_eq!(parsed, Outcome { reason: "it failed".into(), stored: true, ..outcome });
        assert_eq!(Outcome::parse("result=downloading\nid=1\n"), None);
        assert_eq!(Outcome::parse("result=good\n"), None);
        let record = pending(Kind::Previous, "2026.12.0", "2026.12.1", Slot::A);
        assert_eq!(Pending::parse(&record.format()), Some(record));
        assert_eq!(Pending::parse("kind=install\nversion=2026.12.1\nslot=C\nid=1\n"), None);
        assert_eq!(Pending::parse("kind=install\nversion=2026.12.1\nslot=B\n"), None);
        assert_eq!(one_line(&"é".repeat(200)).len(), 254);
    }

    #[test]
    fn result_metadata_is_complete_or_absent() {
        let legacy = "result=good\nid=0123abcd\n";
        assert!(Outcome::parse(legacy).is_some());
        for invalid in ["switched=X", "switched=", "hold_reason=left", "hold_version=old", "hold_version=\nhold_reason=left", "hold_version=old\nhold_reason=", "switched=A\nswitched=B"] {
            assert!(Outcome::parse(&format!("{legacy}{invalid}\n")).is_none(), "{invalid}");
        }
    }

    #[test]
    fn a_slot_on_trial_is_verifying() {
        let trial = status("B", "B", ("good", "none", "2026.12.0"), ("trial", "none", "2026.12.1"), false);
        let record = pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B);
        assert_eq!(resolve(Some(&trial), Some(&record), None, "2026.12.1", InstallState::Idle), Resolution::Verifying("2026.12.1".into()));
        assert_eq!(resolve(Some(&trial), None, None, "2026.12.1", InstallState::Idle), Resolution::Verifying("2026.12.1".into()));
    }

    #[test]
    fn a_good_target_is_a_good_update() {
        let good = status("B", "B", ("good", "none", "2026.12.0"), ("good", "none", "2026.12.1"), false);
        let result = finished(resolve(Some(&good), Some(&pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B)), None, "2026.12.1", InstallState::Idle));
        assert_eq!((result.result, result.version.as_str(), result.hold, result.id.as_deref()), (Phase::Good, "2026.12.1", None, Some("00000000000000aa")));
        let back = finished(resolve(Some(&good), Some(&pending(Kind::Previous, "2026.12.1", "2026.12.2", Slot::B)), None, "2026.12.1", InstallState::Idle));
        assert_eq!(back.result, Phase::Good);
        assert_eq!(back.hold, Some(Hold { version: "2026.12.2".into(), reason: LEFT_HOLD.into() }));
        let old = status("B", "B", ("good", "none", "2026.12.0"), ("good", "none", "2026.11.0"), true);
        let never_written = finished(resolve(Some(&old), Some(&pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B)), None, "2026.11.0", InstallState::Idle));
        assert_eq!((never_written.result, never_written.switched), (Phase::Failed, Some(Slot::B)));
        assert!(never_written.reason.contains("before slot B was written"));
    }

    #[test]
    fn a_failed_trial_rolls_back_and_holds_the_version() {
        let back = status("A", "A", ("good", "none", "2026.12.0"), ("bad", "trial-failed", "2026.12.1"), false);
        let result = finished(resolve(Some(&back), Some(&pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B)), None, "2026.12.0", InstallState::Idle));
        assert_eq!((result.result, result.version.as_str()), (Phase::RolledBack, "2026.12.1"));
        assert_eq!(result.hold, Some(Hold { version: "2026.12.1".into(), reason: TRIAL_FAILED_HOLD.into() }));
        assert!(result.reason.contains("2026.12.0 runs again"));
        let stale = status("A", "A", ("good", "none", "2026.12.0"), ("bad", "trial-failed", "2026.12.1"), true);
        let result = finished(resolve(Some(&stale), Some(&pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B)), Some(Slot::A), "2026.12.0", InstallState::Idle));
        assert_eq!((result.result, result.hold.is_some(), result.switched), (Phase::RolledBack, true, Some(Slot::A)));
        let previous = finished(resolve(Some(&back), Some(&pending(Kind::Previous, "2026.12.1", "2026.12.0", Slot::B)), None, "2026.12.0", InstallState::Idle));
        assert_eq!((previous.result, previous.hold), (Phase::RolledBack, None));
    }

    #[test]
    fn a_retry_cannot_have_failed_a_trial_on_the_install_boot() {
        let record = pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B);
        let old = status("A", "A", ("good", "none", "2026.12.0"), ("bad", "trial-failed", "2026.12.1"), true);
        let result = finished(resolve(Some(&old), Some(&record), Some(Slot::A), "2026.12.0", InstallState::IdleOnInstallBoot));
        assert_eq!((result.result, result.hold, result.id, result.switched), (Phase::Failed, None, Some(record.id), Some(Slot::A)));
    }

    #[test]
    fn a_different_or_missing_trial_version_cannot_hold_an_install() {
        let record = pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B);
        for version in ["2026.11.0", ""] {
            let old = status("A", "A", ("good", "none", "2026.12.0"), ("bad", "trial-failed", version), false);
            let result = finished(resolve(Some(&old), Some(&record), None, "2026.12.0", InstallState::Idle));
            assert_eq!((result.result, result.hold, result.id.as_deref()), (Phase::Failed, None, Some(record.id.as_str())));
        }
    }

    #[test]
    fn an_interrupted_update_fails_without_a_hold() {
        let copy = status("A", "A", ("good", "none", "2026.12.0"), ("bad", "copy-interrupted", "2026.12.1"), false);
        let result = finished(resolve(Some(&copy), Some(&pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B)), None, "2026.12.0", InstallState::Idle));
        assert_eq!((result.result, result.hold), (Phase::Failed, None));
        assert!(result.reason.contains("copy interrupted"));
        let empty = status("A", "A", ("good", "none", "2026.12.0"), ("empty", "none", ""), false);
        assert_eq!(finished(resolve(Some(&empty), Some(&pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B)), None, "2026.12.0", InstallState::Idle)).result, Phase::Failed);
    }

    #[test]
    fn a_live_install_defers_every_old_slot_record_until_rauc_is_idle() {
        let record = pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B);
        for (state, reason) in [("good", "none"), ("bad", "copy-interrupted"), ("bad", "trial-failed"), ("installing", "none")] {
            let old = status("A", "A", ("good", "none", "2026.12.0"), (state, reason, "2026.11.0"), false);
            assert!(matches!(resolve(Some(&old), Some(&record), None, "2026.12.0", InstallState::Writing), Resolution::Unknown(_)), "{state} {reason}");
        }
        let written = status("A", "B", ("good", "none", "2026.12.0"), ("trial", "none", "2026.12.1"), false);
        assert_eq!(resolve(Some(&written), Some(&record), None, "2026.12.0", InstallState::Idle), Resolution::Waiting(record.version.clone()));
        let good = status("B", "B", ("good", "none", "2026.12.0"), ("good", "none", "2026.12.1"), false);
        let result = finished(resolve(Some(&good), Some(&record), None, "2026.12.1", InstallState::Idle));
        assert_eq!((result.result, result.id), (Phase::Good, Some(record.id)));
    }

    #[test]
    fn a_written_slot_waits_for_its_restart() {
        let written = status("A", "B", ("good", "none", "2026.12.0"), ("trial", "none", "2026.12.1"), false);
        let record = pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B);
        assert_eq!(resolve(Some(&written), Some(&record), None, "2026.12.0", InstallState::Idle), Resolution::Waiting("2026.12.1".into()));
        let writing = status("A", "A", ("good", "none", "2026.12.0"), ("installing", "none", "2026.12.1"), false);
        assert!(matches!(resolve(Some(&writing), Some(&record), None, "2026.12.0", InstallState::Writing), Resolution::Unknown(_)));
        let interrupted = finished(resolve(Some(&writing), Some(&record), None, "2026.12.0", InstallState::Idle));
        assert_eq!((interrupted.result, interrupted.hold), (Phase::Failed, None));
        assert!(interrupted.reason.contains("interrupted while slot B was written"));
    }

    #[test]
    fn a_switch_by_golden_is_reported_once_without_a_hold() {
        let moved = status("A", "A", ("good", "none", "2026.12.0"), ("good", "none", "2026.12.1"), true);
        let result = finished(resolve(Some(&moved), None, None, "2026.12.0", InstallState::Idle));
        assert_eq!((result.result, result.version.as_str(), result.hold.clone(), result.switched), (Phase::RolledBack, "2026.12.1", None, Some(Slot::A)));
        assert_eq!(resolve(Some(&moved), None, Some(Slot::A), "2026.12.0", InstallState::Idle), Resolution::Nothing);
        let after_trial = status("A", "A", ("good", "none", "2026.12.0"), ("bad", "trial-failed", "2026.12.1"), true);
        let record = pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B);
        assert_eq!(finished(resolve(Some(&after_trial), Some(&record), None, "2026.12.0", InstallState::Idle)).switched, Some(Slot::A));
        let empty = status("A", "A", ("good", "none", "2026.12.0"), ("empty", "none", ""), true);
        let golden = finished(resolve(Some(&empty), Some(&record), None, "2026.12.0", InstallState::Idle));
        assert_eq!((golden.result, golden.reason.as_str(), golden.id.as_deref()), (Phase::RolledBack, SWITCHED, Some("00000000000000aa")));
    }

    #[test]
    fn an_unreadable_record_is_unknown_only_with_a_pending_change() {
        let invalid = Status::parse("booted=A\nrecord=invalid\n");
        assert_eq!(resolve(Some(&invalid), None, None, "2026.12.0", InstallState::Idle), Resolution::Nothing);
        assert_eq!(resolve(None, None, None, "2026.12.0", InstallState::Idle), Resolution::Nothing);
        let record = pending(Kind::Install, "2026.12.1", "2026.12.0", Slot::B);
        assert!(matches!(resolve(None, Some(&record), None, "2026.12.0", InstallState::Idle), Resolution::Unknown(_)));
    }
}
