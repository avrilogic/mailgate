use std::collections::HashMap;
use std::sync::Mutex;

use crate::kernel::{Duration, Time};

const MAX_FAILURES: usize = 10;
const WINDOW: Duration = Duration::minutes(15);

/// Stops guessing: after ten failed sign-ins for the same e-mail address from
/// the same network address, further ones wait until the window has passed. A
/// sign-in counts as failed from its start until it succeeds, so guesses made
/// all at once get no further than one after the other. It lives in memory
/// because the service is one process; a restart forgets it.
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

    /// Starts a sign-in, unless `key` has to wait. Once a minute it drops keys
    /// whose window has passed; on every call, made-up addresses would make it
    /// slower and slower.
    pub fn start(&self, key: &str, now: Time) -> bool {
        self.with(|f| {
            if f.cleaned.is_none_or(|at| now - at >= Duration::MINUTE) {
                f.cleaned = Some(now);
                f.by_key
                    .retain(|_, list| list.iter().any(|at| recent(at, now)));
            }
            let list = f.by_key.entry(key.to_owned()).or_default();
            list.retain(|at| recent(at, now));
            let free = list.len() < MAX_FAILURES;
            if free {
                list.push(now);
            }
            free
        })
    }

    /// Takes back a sign-in started at `at` whose password nobody could check.
    pub fn take_back(&self, key: &str, at: Time) {
        self.with(|f| {
            if let Some(list) = f.by_key.get_mut(key)
                && let Some(i) = list.iter().position(|t| *t == at)
            {
                list.remove(i);
            }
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
            let at = NOW + Duration::seconds(i);
            assert!(t.start("a", at), "blocked after {i} failures");
        }
        let soon = NOW + Duration::MINUTE;
        assert!(!t.start("a", soon) && t.start("b", soon));
        assert!(t.start("a", NOW + WINDOW), "the first failure is over");
        assert!(!t.start("a", NOW + WINDOW), "the second is not");
        t.succeeded("a");
        assert!(t.start("a", soon), "a success forgets the failures");
    }

    #[test]
    fn what_was_not_checked_does_not_count() {
        let t = Throttle::default();
        for _ in 0..20 {
            assert!(t.start("a", NOW));
            t.take_back("a", NOW);
        }
        t.take_back("b", NOW);
        for _ in 0..10 {
            assert!(t.start("a", NOW));
        }
        t.take_back("a", NOW);
        assert!(t.start("a", NOW) && !t.start("a", NOW), "only one is back");
    }

    /// Keys are dropped when their window has passed, not while it runs.
    #[test]
    fn it_forgets() {
        let t = Throttle::default();
        for _ in 0..10 {
            t.start("a", NOW);
        }
        let later = NOW + Duration::minutes(2);
        t.start("b", later);
        assert!(!t.start("a", later), "cleaning up frees no blocked key");
        t.start("b", NOW + Duration::HOUR);
        assert!(
            !t.with(|f| f.by_key.contains_key("a")),
            "its window has passed"
        );
    }
}
