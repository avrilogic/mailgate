//! The few words every module shares: errors with a kind, the actor of a
//! call, the clock, the source of ids, and work that goes to its end.

use std::fmt;
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

pub use async_trait::async_trait;
pub use time::Duration;
pub use uuid::Uuid;

/// What went wrong in terms of the domain. The rpc edge turns it into a
/// Connect code (`rpcx.rs` in the server), nobody else does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The input breaks a rule on its own.
    Invalid,
    /// There is no such thing, or it belongs to somebody else.
    NotFound,
    /// Nobody is signed in.
    Unauthenticated,
    /// The actor may not do this.
    Forbidden,
    /// A name that must be unique is taken.
    Exists,
    /// The state does not allow it.
    Precondition,
    /// Somebody changed it since the caller read it.
    Conflict,
    /// A limit is reached for now.
    Exhausted,
}

/// A refusal carries a text for the caller. A fault is everything else: it is
/// logged and the caller learns nothing about it.
///
/// Like `anyhow::Error`, this type does not implement `std::error::Error`, so
/// that `?` turns any other error into a fault.
#[derive(Debug)]
pub enum Error {
    Refusal { kind: Kind, msg: String },
    Fault(Box<dyn std::error::Error + Send + Sync>),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// The kind of a refusal.
    pub fn kind(&self) -> Option<Kind> {
        match self {
            Error::Refusal { kind, .. } => Some(*kind),
            Error::Fault(_) => None,
        }
    }

    /// Whether this is a refusal of this kind.
    pub fn is(&self, kind: Kind) -> bool {
        self.kind() == Some(kind)
    }
}

/// Builds a refusal. The text says what is wrong and what to do.
pub fn refusal(kind: Kind, msg: impl Into<String>) -> Error {
    Error::Refusal {
        kind,
        msg: msg.into(),
    }
}

/// Builds a fault from words, which only the log sees.
pub fn fault(msg: impl Into<String>) -> Error {
    Error::Fault(msg.into().into())
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Refusal { msg, .. } => f.write_str(msg),
            Error::Fault(e) => e.fmt(f),
        }
    }
}

impl<E: std::error::Error + Send + Sync + 'static> From<E> for Error {
    fn from(e: E) -> Self {
        Error::Fault(Box::new(e))
    }
}

/// Who makes the call. Every store method over owned data takes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Actor {
    pub id: Uuid,
    pub admin: bool,
    /// The agent connection the call comes through; none when the person
    /// calls in the web app.
    pub connection: Option<Uuid>,
    /// The mailboxes the connection may use. Only meaningful with a
    /// connection; the person themself may use all their mailboxes.
    pub mailboxes: Vec<Uuid>,
}

impl Actor {
    /// Whether the call comes from an agent connection.
    pub fn agent(&self) -> bool {
        self.connection.is_some()
    }

    /// Whether the actor may touch the mailbox at all. The store still checks
    /// that it belongs to the actor.
    pub fn may_use(&self, mailbox: Uuid) -> bool {
        !self.agent() || self.mailboxes.contains(&mailbox)
    }
}

/// Records what happened. It never fails the action, for that already happened.
/// Another module keeps the records.
#[async_trait]
pub trait Record: Send + Sync {
    /// `mailbox` is none when the action is not about one mailbox; `failure`
    /// says why it did not work out.
    async fn record(
        &self,
        actor: &Actor,
        action: &str,
        mailbox: Option<Uuid>,
        object: &str,
        failure: Option<&Error>,
    );
}

/// A point in time, always in UTC.
pub type Time = time::OffsetDateTime;

/// Returns the current time. The core never reads a clock itself.
pub type Clock = fn() -> Time;

/// Returns a new id. The ids ascend with time (UUIDv7), so sorting by id
/// sorts by creation.
pub type Ids = fn() -> Uuid;

/// Tells the operator what went wrong without anybody waiting for it. The
/// server writes it to its log.
pub type Warn = fn(&str);

/// Work on its own.
pub type Work = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Starts work that goes on when nobody waits for it any more.
pub type Spawn = fn(Work);

/// Does it to its end, even if whoever asked goes away meanwhile. A caller
/// that goes away drops what it waits for, and with it the second half of what
/// it began, such as the result of a delivery.
pub async fn to_end<T: Send + 'static>(
    spawn: Spawn,
    work: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    struct Shared<T> {
        done: Option<Result<T>>,
        waiting: Option<Waker>,
    }
    /// Answers also if the work breaks off.
    struct Answer<T>(Arc<Mutex<Shared<T>>>);
    impl<T> Answer<T> {
        fn give(&self, done: Result<T>) {
            let mut shared = self.0.lock().unwrap_or_else(|e| e.into_inner());
            shared.done.get_or_insert(done);
            if let Some(waker) = shared.waiting.take() {
                waker.wake();
            }
        }
    }
    impl<T> Drop for Answer<T> {
        fn drop(&mut self) {
            self.give(Err(fault("the work broke off")));
        }
    }

    let shared = Arc::new(Mutex::new(Shared {
        done: None,
        waiting: None,
    }));
    let answer = Answer(shared.clone());
    spawn(Box::pin(async move {
        let done = work.await;
        answer.give(done);
        // What it was given stays; the answer of `drop` comes too late.
        std::mem::forget(answer);
    }));
    poll_fn(move |cx| {
        let mut shared = shared.lock().unwrap_or_else(|e| e.into_inner());
        match shared.done.take() {
            Some(done) => Poll::Ready(done),
            None => {
                shared.waiting = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn work_goes_to_its_end() {
        let spawn: Spawn = |work| {
            tokio::spawn(work);
        };
        assert_eq!(to_end(spawn, async { Ok(7) }).await.unwrap(), 7);

        let (say, hear) = tokio::sync::oneshot::channel();
        let (go, went) = tokio::sync::oneshot::channel::<()>();
        let work = to_end(spawn, async move {
            let _ = went.await;
            let _ = say.send("done");
            Ok(())
        });
        // Nobody waits for it, and it is done all the same.
        let waited = tokio::time::timeout(std::time::Duration::from_millis(20), work).await;
        assert!(waited.is_err());
        go.send(()).unwrap();
        assert_eq!(hear.await.unwrap(), "done");

        let broken: Result<()> = to_end(spawn, async { panic!("as expected") }).await;
        assert!(matches!(broken, Err(Error::Fault(_))));
    }

    #[test]
    fn an_agent_uses_what_was_granted() {
        let (id, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let person = Actor::default();
        assert!(person.may_use(id));
        let agent = Actor {
            connection: Some(Uuid::from_u128(3)),
            mailboxes: vec![id],
            ..Default::default()
        };
        assert!(agent.may_use(id) && !agent.may_use(other));
    }
}
