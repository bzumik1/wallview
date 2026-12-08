use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

use crate::storage::write_durably;

pub const PAIRING_FILE: &str = "/data/wallview/pairing";
pub const HANDED_TO_LAUNCHER: &str = "Pairing handed to the launcher";
pub const PAIRING_REFUSED: &str = "Pairing refused by Home Assistant, handed to the launcher";
const SIGN_IN_FILE: &str = "/data/wallview/sign-in";
const PROCESS_NAMES: [&str; 2] = ["wallview-browse", "cog"];

pub fn running() -> bool {
    running_in(Path::new("/proc"))
}

fn running_in(proc: &Path) -> bool {
    let Ok(entries) = fs::read_dir(proc) else {
        return false;
    };
    entries
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(|name| name.bytes().all(|byte| byte.is_ascii_digit())))
        .any(|entry| fs::read_to_string(entry.path().join("comm")).is_ok_and(|comm| PROCESS_NAMES.contains(&comm.trim_end())))
}

pub fn restart() {
    let _ = Command::new("killall").args(["wallview-browser", "cog"]).status();
}

pub fn invalidate_sign_in() -> io::Result<()> {
    let generation = fs::read_to_string(SIGN_IN_FILE).ok().and_then(|text| text.trim().parse::<f64>().ok()).unwrap_or(0.0) as u64 + 1;
    write_durably(SIGN_IN_FILE, format!("{generation}\n").as_bytes())
}

pub fn hand_over_pairing(secret: &str) {
    if write_durably(PAIRING_FILE, format!("{secret}\n").as_bytes()).is_ok() {
        restart();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(proc: &Path, pid: &str, comm: &str) {
        fs::create_dir_all(proc.join(pid)).unwrap();
        fs::write(proc.join(pid).join("comm"), format!("{comm}\n")).unwrap();
    }

    #[test]
    fn finds_the_webkit_browser_or_cog_by_their_process_names() {
        let proc = std::env::temp_dir().join(format!("wallview-webkit-proc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&proc);
        process(&proc, "1", "init");
        process(&proc, "self", "wallview-browse");
        process(&proc, "40", "wallview-kiosk");
        process(&proc, "41", "WPEWebProcess");
        assert!(!running_in(&proc));
        process(&proc, "52", "wallview-browse");
        assert!(running_in(&proc));
        fs::remove_dir_all(proc.join("52")).unwrap();
        process(&proc, "53", "cog");
        assert!(running_in(&proc));
        fs::remove_dir_all(&proc).unwrap();
        assert!(!running_in(&proc));
    }
}
