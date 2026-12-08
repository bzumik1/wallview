use std::fs;
use std::path::Path;

use crate::webkit;

pub const CHROMIUM: &str = "chromium";
const SUPERVISOR_PIDFILE: &str = "/run/wallview/kiosk.pid";
const SUPERVISOR_NAME: &str = "wallview-kiosk";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Running {
    Chromium(u32),
    WebKit,
    Neither,
}

pub fn running() -> Running {
    match supervisor() {
        Some(pid) => Running::Chromium(pid),
        None if webkit::running() => Running::WebKit,
        None => Running::Neither,
    }
}

pub fn supervisor() -> Option<u32> {
    supervisor_in(Path::new(SUPERVISOR_PIDFILE), Path::new("/proc"))
}

fn supervisor_in(pidfile: &Path, proc: &Path) -> Option<u32> {
    let pid: u32 = fs::read_to_string(pidfile).ok()?.trim().parse().ok().filter(|pid| *pid > 0)?;
    let comm = fs::read_to_string(proc.join(pid.to_string()).join("comm")).ok()?;
    (comm.trim_end() == SUPERVISOR_NAME).then_some(pid)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Restart {
    pub fresh: bool,
    pub supervisor: Option<u32>,
}

impl Restart {
    pub fn merge(self, newer: Restart) -> Restart {
        Restart { fresh: self.fresh || newer.fresh, supervisor: newer.supervisor }
    }

    pub fn due(self, supervisor: Option<u32>) -> bool {
        self.fresh || self.supervisor == supervisor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_supervisor_counts_only_when_its_pid_is_a_live_wallview_kiosk() {
        let root = std::env::temp_dir().join(format!("wallview-kiosk-pid-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (pidfile, proc) = (root.join("kiosk.pid"), root.join("proc"));
        fs::create_dir_all(proc.join("812")).unwrap();
        assert_eq!(supervisor_in(&pidfile, &proc), None);
        fs::write(&pidfile, "812\n").unwrap();
        assert_eq!(supervisor_in(&pidfile, &proc), None);
        fs::write(proc.join("812/comm"), "sh\n").unwrap();
        assert_eq!(supervisor_in(&pidfile, &proc), None);
        fs::write(proc.join("812/comm"), "wallview-kiosk\n").unwrap();
        assert_eq!(supervisor_in(&pidfile, &proc), Some(812));
        for text in ["0\n", "-812\n", "812 1\n", ""] {
            fs::write(&pidfile, text).unwrap();
            assert_eq!(supervisor_in(&pidfile, &proc), None, "{text:?}");
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_pending_restart_keeps_fresh_and_drops_a_plain_one_for_a_new_supervisor() {
        let plain = |supervisor| Restart { fresh: false, supervisor };
        let fresh = |supervisor| Restart { fresh: true, supervisor };
        assert_eq!(plain(Some(1)).merge(fresh(Some(2))), fresh(Some(2)));
        assert_eq!(fresh(Some(1)).merge(plain(None)), fresh(None));
        assert_eq!(plain(Some(1)).merge(plain(Some(2))), plain(Some(2)));
        assert!(plain(Some(7)).due(Some(7)));
        assert!(!plain(Some(7)).due(Some(8)));
        assert!(!plain(None).due(Some(8)));
        assert!(!plain(Some(7)).due(None));
        assert!(plain(None).due(None));
        assert!(fresh(Some(7)).due(Some(8)));
        assert!(fresh(None).due(None));
    }
}
