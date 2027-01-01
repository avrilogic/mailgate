use std::collections::HashMap;
use std::sync::Mutex;

use crate::kernel::{Duration, Time};

const MAX_FAILURES: usize = 10;
const WINDOW: Duration = Duration::minutes(15);

/// Stops guessing: after ten failed sign-ins for the same e-mail address from
/// the same network address, further ones wait until the window has passed. It
/// lives in memory because the service is one process; a restart forgets it.
#[derive(Default)]
pub(super) struct Throttle(Mutex<Failures>);

#[derive(Default)]
struct Failures {
    by_key: HashMap<String, Vec<Time>>,
    cleaned: Option<Time>,
}

fn recent(at: &Time, now: Time) -> bool {
    now - *at < WINDOW
}

impl Throttle {
    fn with<T>(&self, work: impl FnOnce(&mut Failures) -> T) -> T {
        work(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Whether `key` has to wait.
    pub fn blocked(&self, key: &str, now: Time) -> bool {
        self.with(|f| {
            let failures = f.by_key.get(key).into_iter().flatten();
            failures.filter(|at| recent(at, now)).count() >= MAX_FAILURES
        })
    }

    /// Notes a failed sign-in. Once a minute it drops keys whose window has
    /// passed; on every call, made-up addresses would make it slower and
    /// slower.
    pub fn failed(&self, key: &str, now: Time) {
        self.with(|f| {
            if f.cleaned.is_none_or(|at| now - at >= Duration::MINUTE) {
                f.cleaned = Some(now);
                f.by_key
                    .retain(|_, list| list.iter().any(|at| recent(at, now)));
            }
            let list = f.by_key.entry(key.to_owned()).or_default();
            list.retain(|at| recent(at, now));
            list.push(now);
        });
    }

    /// Forgets the failures of `key`.
    pub fn succeeded(&self, key: &str) {
        self.with(|f| f.by_key.remove(key));
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    const NOW: Time = datetime!(2026-01-02 03:04:05 UTC);

    #[test]
    fn ten_failures_block() {
        let t = Throttle::default();
        for i in 0..10 {
            assert!(!t.blocked("a", NOW), "blocked after {i} failures");
            t.failed("a", NOW + Duration::seconds(i));
        }
        let soon = NOW + Duration::MINUTE;
        assert!(t.blocked("a", soon) && !t.blocked("b", NOW));
        assert!(!t.blocked("a", NOW + WINDOW), "it ends with the window");
        t.succeeded("a");
        assert!(!t.blocked("a", soon), "a success forgets the failures");
    }

    /// Keys are dropped when their window has passed, not while it runs.
    #[test]
    fn it_forgets() {
        let t = Throttle::default();
        for _ in 0..10 {
            t.failed("a", NOW);
        }
        let later = NOW + Duration::minutes(2);
        t.failed("b", later);
        assert!(t.blocked("a", later), "cleaning up frees no blocked key");
        t.failed("b", NOW + Duration::HOUR);
        assert!(!t.blocked("a", NOW), "its window has passed");
    }
}
