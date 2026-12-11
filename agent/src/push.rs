use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Instant;

struct Changes {
    count: Mutex<u64>,
    changed: Condvar,
}

static CHANGES: Changes = Changes { count: Mutex::new(0), changed: Condvar::new() };

impl Changes {
    fn notify(&self) {
        *self.count.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.changed.notify_all();
    }

    fn current(&self) -> u64 {
        *self.count.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait(&self, seen: u64, until: Instant) -> u64 {
        let count = self.count.lock().unwrap_or_else(PoisonError::into_inner);
        let timeout = until.saturating_duration_since(Instant::now());
        let (count, _) = self.changed.wait_timeout_while(count, timeout, |count| *count == seen).unwrap_or_else(PoisonError::into_inner);
        *count
    }
}

pub fn notify() {
    CHANGES.notify();
}

pub fn current() -> u64 {
    CHANGES.current()
}

pub fn wait(seen: u64, until: Instant) -> u64 {
    CHANGES.wait(seen, until)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn a_waiter_wakes_on_a_change_and_otherwise_at_its_deadline() {
        let changes = std::sync::Arc::new(Changes { count: Mutex::new(0), changed: Condvar::new() });
        let start = Instant::now();
        assert_eq!(changes.wait(0, start + Duration::from_millis(50)), 0);
        assert!(start.elapsed() >= Duration::from_millis(50));
        let notifier = changes.clone();
        let started = Instant::now();
        let worker = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            notifier.notify();
        });
        assert_eq!(changes.wait(0, started + Duration::from_secs(10)), 1);
        assert!(started.elapsed() < Duration::from_secs(5));
        worker.join().unwrap();
        assert_eq!(changes.wait(0, started), 1);
        assert_eq!(changes.current(), 1);
    }
}
