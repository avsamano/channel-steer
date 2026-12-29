//! Keeps a problem that goes on for hours from filling the log with the same line.

use std::time::{Duration, Instant};

const SAME: Duration = Duration::from_secs(3600);
const CHANGED: Duration = Duration::from_secs(600);

#[derive(Default)]
pub struct Quiet {
    said: Option<(String, Instant)>,
    open: bool,
}

impl Quiet {
    /// Whether to log this failure. The same one is logged once an hour, and a new one
    /// within ten minutes, even if it comes and goes in between.
    pub fn failed(&mut self, why: &str, now: Instant) -> bool {
        let speak = self.said.as_ref().is_none_or(|(text, at)| {
            let age = now.duration_since(*at);
            age >= SAME || (text != why && age >= CHANGED)
        });
        if speak {
            self.said = Some((why.to_string(), now));
            self.open = true;
        }
        speak
    }

    /// Whether to log that it's working again. True only after a logged failure.
    pub fn worked(&mut self) -> bool {
        std::mem::take(&mut self.open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, secs: u64) -> Instant {
        start + Duration::from_secs(secs)
    }

    #[test]
    fn a_day_long_outage_logs_once_an_hour() {
        let (t, mut q) = (Instant::now(), Quiet::default());
        let lines = (0..24 * 180).filter(|i| q.failed("down", at(t, i * 20))).count();
        assert_eq!(lines, 24);
        assert!(q.worked() && !q.worked());
    }

    #[test]
    fn coming_and_going_stays_quiet() {
        let (t, mut q) = (Instant::now(), Quiet::default());
        let mut lines = 0;
        for i in 0..180 {
            lines += usize::from(if i % 2 == 0 { q.failed("down", at(t, i * 20)) } else { q.worked() });
        }
        assert_eq!(lines, 2);
    }

    #[test]
    fn a_different_problem_is_still_reported() {
        let (t, mut q) = (Instant::now(), Quiet::default());
        assert!(q.failed("down", t));
        assert!(!q.failed("bad key", at(t, 20)));
        assert!(q.failed("bad key", at(t, 620)));
    }
}
