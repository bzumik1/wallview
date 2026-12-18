use std::io::{self, BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

pub type Notify = Arc<dyn Fn() + Send + Sync>;

const OVERRUN: &str = "overrun!!!";
const UNDERRUN: &str = "underrun!!!";

pub fn is_overrun(line: &str) -> bool {
    line.contains(OVERRUN)
}

pub fn is_underrun(line: &str) -> bool {
    line.contains(UNDERRUN)
}

pub fn is_trouble(line: &str) -> bool {
    is_overrun(line) || is_underrun(line)
}

pub fn watch(stderr: impl Read + Send + 'static, name: &'static str, notify: Notify, each: impl FnMut(&str) + Send + 'static) -> io::Result<JoinHandle<()>> {
    watch_printing(stderr, name, Arc::new(AtomicBool::new(true)), notify, each)
}

pub fn watch_printing(stderr: impl Read + Send + 'static, name: &'static str, print: Arc<AtomicBool>, notify: Notify, mut each: impl FnMut(&str) + Send + 'static) -> io::Result<JoinHandle<()>> {
    thread::Builder::new().name(name.into()).spawn(move || {
        let mut lines = BufReader::new(stderr);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            match lines.read_until(b'\n', &mut bytes) {
                Ok(0) => break,
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
            let line = String::from_utf8_lossy(&bytes);
            let line = line.trim_end_matches(['\n', '\r']);
            if print.load(Ordering::SeqCst) {
                eprintln!("{line}");
            }
            each(line);
            if is_trouble(line) {
                notify();
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    fn counted(text: &[u8]) -> (u64, Vec<String>) {
        let count = Arc::new(AtomicU64::new(0));
        let counting = count.clone();
        let notify: Notify = Arc::new(move || {
            counting.fetch_add(1, Ordering::SeqCst);
        });
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seeing = seen.clone();
        watch(Cursor::new(text.to_vec()), "test-watch", notify, move |line| seeing.lock().unwrap().push(line.to_string())).unwrap().join().unwrap();
        let lines = seen.lock().unwrap().clone();
        (count.load(Ordering::SeqCst), lines)
    }

    #[test]
    fn overrun_and_underrun_lines_are_counted_and_other_lines_are_ignored() {
        let text = b"overrun!!! (at least 3.2 ms long)\nunderrun!!! (at least 1.0 ms long)\narecord: pcm_read:2096: read error\nsomething about runs\noverrun\nunderrun!!!\n";
        let (count, lines) = counted(text);
        assert_eq!(count, 3);
        assert_eq!(lines.len(), 6);
    }

    #[test]
    fn a_last_line_without_a_newline_counts_and_an_empty_stream_does_not() {
        assert_eq!(counted(b"overrun!!!\nunderrun!!! (at least 1 ms").0, 2);
        assert_eq!(counted(b"").0, 0);
        assert_eq!(counted(b"overrun!").0, 0);
    }

    #[test]
    fn bytes_that_are_not_text_do_not_end_the_reading() {
        let (count, lines) = counted(b"\xff\xfe garbage\noverrun!!!\n\xc3\nunderrun!!!\r\n");
        assert_eq!(count, 2);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[3], "underrun!!!");
    }

    #[test]
    fn the_kinds_are_told_apart() {
        assert!(is_overrun("overrun!!! (at least 1 ms long)") && !is_underrun("overrun!!!"));
        assert!(is_underrun("underrun!!!") && !is_overrun("underrun!!!"));
        assert!(!is_trouble("overrun") && !is_trouble("underrun"));
    }
}
