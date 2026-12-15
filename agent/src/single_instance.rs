use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub const LOCK_FILE: &str = "/run/wallview-agent.lock";

pub fn acquire(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(path)?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}

pub fn acquire_or_exit() -> File {
    match acquire(Path::new(LOCK_FILE)) {
        Ok(lock) => lock,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            eprintln!("wallview-agent: another agent is already running ({LOCK_FILE} is locked); this one does not start");
            std::process::exit(1);
        }
        Err(error) => {
            eprintln!("wallview-agent: cannot lock {LOCK_FILE}: {error}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lock_path(name: &str) -> std::path::PathBuf {
        let directory = std::env::temp_dir().join(format!("wallview-single-instance-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        directory.join("agent.lock")
    }

    #[test]
    fn a_second_holder_is_refused_while_the_first_lives() {
        let path = lock_path("refused");
        let first = acquire(&path).unwrap();
        let refusal = acquire(&path).unwrap_err();
        assert_eq!(refusal.kind(), io::ErrorKind::WouldBlock);
        drop(first);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_lock_is_free_again_once_the_holder_is_gone() {
        let path = lock_path("released");
        drop(acquire(&path).unwrap());
        let second = acquire(&path).unwrap();
        drop(second);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn separate_lock_files_do_not_block_each_other() {
        let first_path = lock_path("first");
        let second_path = lock_path("second");
        let first = acquire(&first_path).unwrap();
        let second = acquire(&second_path).unwrap();
        drop((first, second));
        std::fs::remove_dir_all(first_path.parent().unwrap()).unwrap();
        std::fs::remove_dir_all(second_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_lock_file_that_cannot_be_created_is_an_error_not_a_refusal() {
        let path = lock_path("missing").parent().unwrap().join("absent").join("agent.lock");
        let error = acquire(&path).unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::WouldBlock);
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }

    #[test]
    #[ignore = "started by a_killed_holder_does_not_keep_the_lock"]
    fn hold_the_lock_until_killed() {
        let Some(path) = std::env::var_os("WALLVIEW_TEST_LOCK_FILE") else {
            return;
        };
        let _lock = acquire(Path::new(&path)).unwrap();
        println!("locked");
        std::thread::sleep(std::time::Duration::from_secs(600));
    }

    #[test]
    fn a_killed_holder_does_not_keep_the_lock() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        let path = lock_path("killed");
        let mut holder = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "--nocapture", "single_instance::tests::hold_the_lock_until_killed"])
            .env("WALLVIEW_TEST_LOCK_FILE", &path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(holder.stdout.take().unwrap());
        let announced = output.lines().map_while(Result::ok).any(|line| line == "locked");
        let refusal = acquire(&path).err().map(|error| error.kind());
        holder.kill().unwrap();
        holder.wait().unwrap();
        assert!(announced);
        assert_eq!(refusal, Some(io::ErrorKind::WouldBlock));
        drop(acquire(&path).unwrap());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
