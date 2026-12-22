use std::fs;
use std::io::ErrorKind;
use std::sync::{Arc, LazyLock, Mutex};

use crate::{clock, radio, storage, update};

const NETWORK_PENDING: &str = "/data/wallview/network-pending";
const NETWORK_LIMIT: u64 = 300;
const NETWORK_ERROR: &str = "Cannot verify the network trial. Check network-pending over SSH.";
const RADIO_RECOVERY: &str = "A radio flash needs recovery. Check Radio status.";
const BUS_ERROR: &str = "Cannot verify RAUC status. Check the system bus over SSH.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Restart,
    Install,
    Previous,
    Radio,
    Network,
}

impl Kind {
    fn reason(self) -> &'static str {
        match self {
            Self::Restart => "The panel is restarting.",
            Self::Install => "A WallView OS update is running.",
            Self::Previous => "A previous version switch is running.",
            Self::Radio => "The radio is being flashed.",
            Self::Network => "A network trial is running.",
        }
    }
}

#[derive(Default)]
struct State {
    owner: Option<Kind>,
    radio_repair: bool,
    refusal: Option<&'static str>,
    changes: u64,
}

impl State {
    fn refuse(&mut self, reason: &'static str) -> &'static str {
        self.refusal = Some(reason);
        self.changes += 1;
        reason
    }
}

fn log_refusal(reason: &'static str) -> &'static str {
    crate::log_notice!("operation refused: {reason}");
    reason
}

#[derive(Clone, Default)]
pub(crate) struct Gate(Arc<Mutex<State>>);

static SHARED: LazyLock<Gate> = LazyLock::new(Gate::default);

pub struct Reservation {
    gate: Gate,
    kind: Kind,
    restarting: bool,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.restarting {
            self.gate.0.lock().unwrap().owner = None;
        }
    }
}

impl Reservation {
    pub(crate) fn restarting(mut self) {
        self.restarting = true;
    }

    pub fn finish_network(self) -> std::io::Result<()> {
        assert_eq!(self.kind, Kind::Network);
        storage::remove_durably(NETWORK_PENDING)
    }
}

impl Gate {
    pub(crate) fn shared() -> Self {
        if cfg!(test) { Self::default() } else { SHARED.clone() }
    }

    pub(crate) fn refusal(&self) -> Option<&'static str> {
        self.0.lock().unwrap().refusal
    }

    pub(crate) fn changes(&self) -> u64 {
        self.0.lock().unwrap().changes
    }

    pub(crate) fn set_radio_repair(&self, needed: bool) {
        let mut state = self.0.lock().unwrap();
        if state.radio_repair != needed {
            state.radio_repair = needed;
            state.changes += 1;
        }
    }

    pub(crate) fn radio_repair(&self) -> bool {
        self.0.lock().unwrap().radio_repair
    }

    pub(crate) fn refuse(&self, reason: &'static str) -> &'static str {
        self.0.lock().unwrap().refuse(reason);
        log_refusal(reason)
    }

    fn claim(&self, kind: Kind) -> Result<Reservation, &'static str> {
        let mut state = self.0.lock().unwrap();
        if let Some(owner) = state.owner {
            return Err(state.refuse(owner.reason()));
        }
        if state.radio_repair && kind == Kind::Network {
            return Err(state.refuse(RADIO_RECOVERY));
        }
        state.owner = Some(kind);
        if state.refusal.take().is_some() {
            state.changes += 1;
        }
        Ok(Reservation { gate: self.clone(), kind, restarting: false })
    }

    pub(crate) fn reserve(&self, kind: Kind) -> Result<Reservation, &'static str> {
        let reservation = self.claim(kind).map_err(log_refusal)?;
        if !cfg!(test) {
            check(self, kind).map_err(|reason| self.refuse(reason))?;
        }
        Ok(reservation)
    }
}

fn network_active(text: &str, boot: &str, now: u64) -> Result<bool, &'static str> {
    let (id, started) = text.trim().split_once(' ').ok_or(NETWORK_ERROR)?;
    if id.len() != 8 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(NETWORK_ERROR);
    }
    let started: u64 = started.parse().map_err(|_| NETWORK_ERROR)?;
    Ok(id == boot && now.checked_sub(started).ok_or(NETWORK_ERROR)? < NETWORK_LIMIT)
}

fn check(gate: &Gate, kind: Kind) -> Result<(), &'static str> {
    if !storage::ready() {
        return Err("Settings storage is not ready.");
    }
    if let Some(pending) = update::pending_change()? {
        if kind != Kind::Restart || !update::awaits_first_boot(&pending) {
            return Err("An OS change is pending. Check Last update detail.");
        }
    }
    if kind != Kind::Radio {
        let marker = radio::flash_pending();
        if marker.is_err() {
            gate.set_radio_repair(true);
        }
        if kind == Kind::Network && !matches!(marker, Ok(false)) {
            return Err(RADIO_RECOVERY);
        }
    }
    match fs::read_to_string(NETWORK_PENDING) {
        Ok(text) => {
            if network_active(&text, &clock::boot_id().ok_or(NETWORK_ERROR)?, clock::uptime() as u64)? {
                return Err(Kind::Network.reason());
            }
            storage::remove_durably(NETWORK_PENDING).map_err(|_| NETWORK_ERROR)?;
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(NETWORK_ERROR),
    }
    if radio::reboots_held() {
        return Err("Restarts are held for maintenance. Check the supervisor hold.");
    }
    match update::rauc_busy() {
        Some(false) => Ok(()),
        Some(true) => Err("RAUC is busy. Check Last update detail."),
        None => Err(BUS_ERROR),
    }
}

pub fn reserve_network() -> Result<Reservation, &'static str> {
    let reservation = SHARED.reserve(Kind::Network)?;
    let boot = clock::boot_id().ok_or_else(|| SHARED.refuse(NETWORK_ERROR))?;
    let record = format!("{boot} {}\n", clock::uptime() as u64);
    storage::write_durably(NETWORK_PENDING, record.as_bytes()).map_err(|_| SHARED.refuse(NETWORK_ERROR))?;
    Ok(reservation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::thread;

    #[test]
    fn only_the_first_request_can_act_and_no_refusal_is_queued() {
        use Kind::*;
        let kinds = [Restart, Install, Previous, Radio, Network];
        for first in kinds {
            for second in kinds {
                let gate = Gate::default();
                let barrier = Barrier::new(2);
                thread::scope(|scope| {
                    scope.spawn(|| {
                        let _owner = gate.reserve(first).unwrap();
                        barrier.wait();
                        barrier.wait();
                    });
                    barrier.wait();
                    let refusal = gate.reserve(second).err();
                    barrier.wait();
                    assert_eq!(refusal, Some(first.reason()));
                });
                assert_eq!(gate.refusal(), Some(first.reason()));
                assert!(gate.reserve(second).is_ok());
                assert_eq!(gate.refusal(), None);
            }
        }
    }

    #[test]
    fn delayed_logging_cannot_restore_an_old_refusal() {
        let gate = Gate::default();
        let owner = gate.reserve(Kind::Install).unwrap();
        let reason = gate.claim(Kind::Restart).err().unwrap();
        assert_eq!(gate.refusal(), Some(Kind::Install.reason()));
        assert_eq!(gate.changes(), 1);
        drop(owner);
        let _next = gate.reserve(Kind::Radio).unwrap();
        assert_eq!(log_refusal(reason), Kind::Install.reason());
        assert_eq!(gate.refusal(), None);
        assert_eq!(gate.changes(), 2);
    }

    #[test]
    fn network_recovery_is_bounded_by_boot_and_uptime() {
        let marker = "0123abcd 100\n";
        assert_eq!(network_active(marker, "0123abcd", 399), Ok(true));
        assert_eq!(network_active(marker, "0123abcd", 400), Ok(false));
        assert_eq!(network_active(marker, "0123abce", 1), Ok(false));
        assert!(network_active(marker, "0123abcd", 1).is_err());
        assert!(network_active("invalid", "0123abcd", 400).is_err());
    }
}
