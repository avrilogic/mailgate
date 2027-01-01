//! Cuts a running call when the right to it has ended. It asks again every few
//! seconds instead of being told: so it covers every way to end, a session
//! that runs out included, and nobody has to keep a list of running calls.

use std::time::Duration;

use mailgate_core::kernel::{Error, Kind, Result};

/// How often a running call is checked again. Most calls are over before the
/// first time.
const EVERY: Duration = Duration::from_secs(2);

/// Waits until `check` refuses with `Kind::Unauthenticated`, and returns that
/// refusal. A check that cannot tell, because the database is away, ends
/// nothing.
pub async fn ended<F: Future<Output = Result<()>>>(check: impl Fn() -> F) -> Error {
    let mut tick = tokio::time::interval(EVERY);
    tick.tick().await; // the first one comes at once
    loop {
        tick.tick().await;
        if let Err(e) = check().await
            && e.is(Kind::Unauthenticated)
        {
            return e;
        }
    }
}

/// Does `work` unless the right to it ends first. What is cut is dropped; what
/// must not be cut goes to its end by `kernel::to_end`.
pub async fn run<T, F: Future<Output = Result<()>>>(
    check: impl Fn() -> F,
    work: impl Future<Output = T>,
) -> Result<T> {
    tokio::select! {
        biased;
        done = work => Ok(done),
        e = ended(check) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use mailgate_core::kernel::{fault, refusal};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn cuts_when_the_right_has_ended() {
        let done = run(async || Ok(()), async { 7 }).await;
        assert_eq!(done.unwrap(), 7);

        let active = AtomicBool::new(true);
        let check = async || match active.load(Ordering::SeqCst) {
            true => Err(fault("the database is away")),
            false => Err(refusal(Kind::Unauthenticated, "ended")),
        };
        let work = async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            active.store(false, Ordering::SeqCst);
            std::future::pending::<()>().await;
        };
        let e = run(check, work).await.unwrap_err();
        assert!(e.is(Kind::Unauthenticated));
    }
}
