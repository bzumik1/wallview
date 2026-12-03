use super::spool::{Event, Severity};

pub const WINDOW: f64 = 600.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Occurrence {
    pub boot: String,
    pub up: Option<f64>,
    pub utc: Option<i64>,
}

impl Occurrence {
    pub fn of(event: &Event) -> Self {
        Occurrence { boot: event.boot.clone(), up: event.up, utc: event.utc }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Incident {
    pub id: String,
    pub kind: String,
    pub severity: Severity,
    pub detail: String,
    pub seq: String,
    pub count: u32,
    pub first: Occurrence,
    pub last: Occurrence,
    pub files: Vec<String>,
}

struct Window {
    kind: String,
    cause: String,
    started: f64,
    count: u32,
    severity: Severity,
    first: Occurrence,
    last: Option<(Event, String)>,
    files: Vec<String>,
}

#[derive(Default)]
pub struct Merger {
    windows: Vec<Window>,
}

pub fn cause(detail: &str) -> String {
    detail.chars().filter(|character| !character.is_ascii_digit()).collect()
}

impl Merger {
    pub fn add(&mut self, event: Event, detail: String, at: f64) -> Option<Incident> {
        let cause = cause(&detail);
        if let Some(window) = self.windows.iter_mut().find(|window| window.kind == event.kind && window.cause == cause && at < window.started + WINDOW) {
            window.count += 1;
            window.severity = window.severity.max(event.severity);
            window.files.push(event.name.clone());
            window.last = Some((event, detail));
            return None;
        }
        let incident = Incident {
            id: event.name.clone(),
            kind: event.kind.clone(),
            severity: event.severity,
            detail,
            seq: event.seq.clone(),
            count: 1,
            first: Occurrence::of(&event),
            last: Occurrence::of(&event),
            files: vec![event.name.clone()],
        };
        self.windows.push(Window {
            kind: event.kind,
            cause,
            started: at,
            count: 1,
            severity: event.severity,
            first: incident.first.clone(),
            last: None,
            files: Vec::new(),
        });
        Some(incident)
    }

    pub fn expire(&mut self, now: f64) -> Vec<Incident> {
        let mut summaries = Vec::new();
        self.windows.retain_mut(|window| {
            if now < window.started + WINDOW {
                return true;
            }
            if let Some((event, detail)) = window.last.take() {
                summaries.push(Incident {
                    id: event.name.clone(),
                    kind: window.kind.clone(),
                    severity: window.severity,
                    detail,
                    seq: event.seq.clone(),
                    count: window.count,
                    first: window.first.clone(),
                    last: Occurrence::of(&event),
                    files: std::mem::take(&mut window.files),
                });
            }
            false
        });
        summaries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(name: &str, kind: &str, detail: &str, up: f64) -> Event {
        Event {
            name: name.into(),
            kind: kind.into(),
            severity: Severity::Warning,
            boot: "1a2b3c4d".into(),
            seq: "5".into(),
            up: Some(up),
            utc: None,
            detail: detail.into(),
        }
    }

    #[test]
    fn the_first_goes_out_at_once_and_one_summary_follows_at_the_window_end() {
        let mut merger = Merger::default();
        let first = merger.add(event("a", "browser_recovery", "crash reload 1", 100.0), "crash reload 1".into(), 100.0).unwrap();
        assert_eq!((first.id.as_str(), first.count, first.files.clone()), ("a", 1, vec!["a".to_string()]));
        assert!(merger.add(event("b", "browser_recovery", "crash reload 2", 200.0), "crash reload 2".into(), 200.0).is_none());
        let mut critical = event("c", "browser_recovery", "crash reload 3", 300.0);
        critical.severity = Severity::Critical;
        assert!(merger.add(critical, "crash reload 3".into(), 300.0).is_none());
        assert!(merger.expire(699.0).is_empty());
        let summaries = merger.expire(700.0);
        assert_eq!(summaries.len(), 1);
        let summary = &summaries[0];
        assert_eq!((summary.id.as_str(), summary.count, summary.severity), ("c", 3, Severity::Critical));
        assert_eq!(summary.files, vec!["b".to_string(), "c".to_string()]);
        assert_eq!(summary.first.up, Some(100.0));
        assert_eq!(summary.last.up, Some(300.0));
        assert_eq!(summary.detail, "crash reload 3");
        assert!(merger.add(event("d", "browser_recovery", "crash reload 4", 701.0), "crash reload 4".into(), 701.0).is_some());
    }

    #[test]
    fn a_single_incident_gets_no_summary_and_other_causes_do_not_merge() {
        let mut merger = Merger::default();
        assert!(merger.add(event("a", "network_recovery", "restart ok", 0.0), "restart ok".into(), 0.0).is_some());
        assert!(merger.add(event("b", "network_recovery", "sdio reset ok", 1.0), "sdio reset ok".into(), 1.0).is_some());
        assert!(merger.add(event("c", "browser_recovery", "restart ok", 2.0), "restart ok".into(), 2.0).is_some());
        assert!(merger.expire(10_000.0).is_empty());
    }

    #[test]
    fn the_cause_ignores_digits() {
        assert_eq!(cause("killed cog (1234) after 12 s"), "killed cog () after  s");
    }
}
