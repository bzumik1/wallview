use std::io::{Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(20);
const MAX_OUTPUT: u64 = 1 << 20;

fn wait(mut child: Child, limit: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                thread::spawn(move || child.wait());
                return None;
            }
        }
    }
}

pub fn run(program: &str, arguments: &[&str], limit: Duration) -> bool {
    Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
        .and_then(|child| wait(child, limit))
        .is_some_and(|status| status.success())
}

pub fn output(program: &str, arguments: &[&str], limit: Duration) -> Option<String> {
    let mut child = Command::new(program).args(arguments).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let stdout = child.stdout.take()?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.take(MAX_OUTPUT).read_to_end(&mut bytes);
        let _ = sender.send(bytes);
    });
    let started = Instant::now();
    let status = wait(child, limit)?;
    let bytes = receiver.recv_timeout(limit.saturating_sub(started.elapsed()).max(POLL)).ok()?;
    status.success().then(|| String::from_utf8_lossy(&bytes).into_owned())
}

pub fn exchange(program: &str, arguments: &[&str], input: &[u8], limit: Duration) -> Option<(Option<i32>, Vec<u8>)> {
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;
    let input = input.to_vec();
    thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.take(MAX_OUTPUT).read_to_end(&mut bytes);
        let _ = sender.send(bytes);
    });
    let started = Instant::now();
    let status = wait(child, limit)?;
    let bytes = receiver.recv_timeout(limit.saturating_sub(started.elapsed()).max(POLL)).ok()?;
    Some((status.code(), bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exchanges_input_for_output_and_exit_code() {
        let (code, output) = exchange("sh", &["-c", "tr a-z A-Z; exit 4"], b"secret", Duration::from_secs(5)).unwrap();
        assert_eq!(code, Some(4));
        assert_eq!(output, b"SECRET");
        assert!(exchange("sleep", &["10"], b"", Duration::from_millis(200)).is_none());
    }

    #[test]
    fn returns_output_and_gives_up_after_the_limit() {
        assert_eq!(output("sh", &["-c", "echo hello"], Duration::from_secs(5)).as_deref(), Some("hello\n"));
        assert!(output("sh", &["-c", "exit 3"], Duration::from_secs(5)).is_none());
        let start = Instant::now();
        assert!(!run("sleep", &["10"], Duration::from_millis(200)));
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(run("true", &[], Duration::from_secs(5)));
        assert!(!run("/nonexistent/program", &[], Duration::from_secs(1)));
        let start = Instant::now();
        assert!(output("sh", &["-c", "sleep 10 & echo started"], Duration::from_millis(300)).is_none());
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
