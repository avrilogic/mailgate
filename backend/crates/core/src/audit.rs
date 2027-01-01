//! The record of what agents and people did with mail: which connection, which
//! action, which mailbox and object, and how it ended. It never keeps message
//! bodies or secrets. Other modules write to it through `kernel::Record`.

use std::sync::Arc;

use crate::kernel::{
    Actor, Clock, Duration, Error, Ids, Kind, Record, Result, Spawn, Time, Uuid, Warn, async_trait,
    refusal, to_end,
};

/// How an action ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    /// A rule said no; the detail has the reason.
    Refused,
    Failed,
}

impl Outcome {
    pub const ALL: [Outcome; 3] = [Outcome::Ok, Outcome::Refused, Outcome::Failed];

    /// Its name in the database.
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Ok => "ok",
            Outcome::Refused => "refused",
            Outcome::Failed => "error",
        }
    }
}

const MAX_DETAIL: usize = 300;

/// One line of the record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: Uuid,
    pub account: Uuid,
    pub at: Time,
    /// None when the person acted in the web app.
    pub connection: Option<Uuid>,
    pub action: String,
    /// None when the action is not about one mailbox.
    pub mailbox: Option<Uuid>,
    pub object: String,
    pub outcome: Outcome,
    pub detail: String,
}

/// How long entries are kept.
pub const KEEP: Duration = Duration::days(365);

/// Selects a page, newest first.
#[derive(Clone, Copy, Debug, Default)]
pub struct Filter {
    pub connection: Option<Uuid>,
    pub mailbox: Option<Uuid>,
    /// Only what is older than this entry.
    pub before: Option<Uuid>,
    pub limit: i32,
}

/// Keeps entries; `list` sees only the actor's own.
#[async_trait]
pub trait Store: Send + Sync {
    async fn insert(&self, e: &Entry) -> Result<()>;
    /// Deletes entries older than `before` and says how many.
    async fn prune(&self, before: Time) -> Result<u64>;
    async fn list(&self, actor: &Actor, f: &Filter) -> Result<Vec<Entry>>;
}

/// Records and lists.
#[derive(Clone)]
pub struct Service {
    pub store: Arc<dyn Store>,
    /// Hears of every new entry, with the account it belongs to.
    pub changed: Option<Arc<dyn Fn(Uuid) + Send + Sync>>,
    pub now: Clock,
    pub new_id: Ids,
    pub spawn: Spawn,
    pub warn: Warn,
}

#[async_trait]
impl Record for Service {
    /// A failure to record goes to the operator and does not fail the action:
    /// the action already happened.
    async fn record(
        &self,
        actor: &Actor,
        action: &str,
        mailbox: Option<Uuid>,
        object: &str,
        failure: Option<&Error>,
    ) {
        let (outcome, detail) = match failure {
            None => (Outcome::Ok, String::new()),
            Some(Error::Refusal { msg, .. }) => {
                (Outcome::Refused, msg.chars().take(MAX_DETAIL).collect())
            }
            Some(Error::Fault(_)) => (Outcome::Failed, "internal error".into()),
        };
        let entry = Entry {
            id: (self.new_id)(),
            account: actor.id,
            at: (self.now)(),
            connection: actor.connection,
            action: action.into(),
            mailbox,
            object: object.into(),
            outcome,
            detail,
        };
        let me = self.clone();
        let written = to_end(self.spawn, async move {
            me.store.insert(&entry).await.inspect_err(|e| {
                (me.warn)(&format!("audit entry {} lost: {e}", entry.action));
            })?;
            if let Some(changed) = &me.changed {
                changed(entry.account);
            }
            Ok(())
        });
        // Whoever acted learns nothing about it.
        let _ = written.await;
    }
}

const DEFAULT_PAGE: i32 = 50;
const MAX_PAGE: i32 = 200;

impl Service {
    /// A page and the id the next page starts after.
    pub async fn list(&self, actor: &Actor, mut f: Filter) -> Result<(Vec<Entry>, Option<Uuid>)> {
        let size = match f.limit {
            0 => DEFAULT_PAGE,
            1..=MAX_PAGE => f.limit,
            _ => {
                let words = format!("page size must be 1 to {MAX_PAGE}");
                return Err(refusal(Kind::Invalid, words));
            }
        };
        // One more tells whether there is a next page.
        f.limit = size + 1;
        let mut rows = self.store.list(actor, &f).await?;
        let more = rows.len() > size as usize;
        rows.truncate(size as usize);
        let next = rows.last().filter(|_| more).map(|e| e.id);
        Ok((rows, next))
    }

    /// Deletes what is older than `KEEP` and says how many.
    pub async fn prune(&self) -> Result<u64> {
        self.store.prune((self.now)() - KEEP).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use time::macros::datetime;

    use crate::kernel::fault;

    use super::*;

    const NOW: Time = datetime!(2026-12-29 12:00 UTC);

    /// Newest last, and it is away when told so.
    #[derive(Default)]
    struct Fake {
        entries: Mutex<Vec<Entry>>,
        away: bool,
    }

    #[async_trait]
    impl Store for Fake {
        async fn insert(&self, e: &Entry) -> Result<()> {
            if self.away {
                return Err(fault("the database is away"));
            }
            tokio::task::yield_now().await;
            self.entries.lock().unwrap().push(e.clone());
            Ok(())
        }

        async fn prune(&self, before: Time) -> Result<u64> {
            assert_eq!(before, datetime!(2025-12-29 12:00 UTC));
            Ok(3)
        }

        async fn list(&self, _: &Actor, f: &Filter) -> Result<Vec<Entry>> {
            let entries = self.entries.lock().unwrap();
            let newest = entries.iter().rev();
            Ok(newest.take(f.limit as usize).cloned().collect())
        }
    }

    static WARNED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn service(store: Arc<Fake>, heard: &Arc<Mutex<Vec<Uuid>>>) -> Service {
        let heard = heard.clone();
        Service {
            store,
            changed: Some(Arc::new(move |id| heard.lock().unwrap().push(id))),
            now: || NOW,
            new_id: Uuid::now_v7,
            spawn: |work| {
                tokio::spawn(work);
            },
            warn: |words| WARNED.lock().unwrap().push(words.into()),
        }
    }

    fn actor() -> Actor {
        Actor {
            id: Uuid::from_u128(1),
            connection: Some(Uuid::from_u128(2)),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn outcomes() {
        let (store, heard) = (Arc::new(Fake::default()), Arc::default());
        let s = service(store.clone(), &heard);
        let refused = |words: &str| Some(refusal(Kind::Invalid, words));
        for (failure, outcome, detail) in [
            (None, Outcome::Ok, String::new()),
            (refused("no"), Outcome::Refused, "no".into()),
            (refused(&"ä".repeat(301)), Outcome::Refused, "ä".repeat(300)),
            (
                Some(fault("a secret")),
                Outcome::Failed,
                "internal error".into(),
            ),
        ] {
            let mailbox = Some(Uuid::from_u128(3));
            s.record(&actor(), "do", mailbox, "it", failure.as_ref())
                .await;
            let got = store.entries.lock().unwrap().pop().unwrap();
            let want = Entry {
                id: got.id,
                account: actor().id,
                at: NOW,
                connection: actor().connection,
                action: "do".into(),
                mailbox,
                object: "it".into(),
                outcome,
                detail,
            };
            assert_eq!(got, want);
        }
        assert_eq!(*heard.lock().unwrap(), [actor().id; 4]);
    }

    #[tokio::test]
    async fn never_in_the_way() {
        let heard = Arc::default();
        let away = Arc::new(Fake {
            away: true,
            ..Default::default()
        });
        let s = service(away, &heard);
        s.record(&actor(), "do", None, "", None).await;
        assert!(heard.lock().unwrap().is_empty());
        assert_eq!(
            *WARNED.lock().unwrap(),
            ["audit entry do lost: the database is away"]
        );

        // Whoever acted goes away as soon as it began.
        let store = Arc::new(Fake::default());
        let s = service(store.clone(), &heard);
        let actor = actor();
        let mut record = s.record(&actor, "do", None, "", None);
        let begun = std::future::poll_fn(|cx| std::task::Poll::Ready(record.as_mut().poll(cx)));
        assert!(begun.await.is_pending());
        drop(record);
        while heard.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        assert_eq!(store.entries.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn pages() {
        let (store, heard) = (Arc::new(Fake::default()), Arc::default());
        let s = service(store.clone(), &heard);
        for _ in 0..51 {
            s.record(&actor(), "do", None, "", None).await;
        }
        for (limit, want, more) in [(0, 50, true), (50, 50, true), (51, 51, false)] {
            let f = Filter {
                limit,
                ..Default::default()
            };
            let (rows, next) = s.list(&actor(), f).await.unwrap();
            assert_eq!(rows.len(), want, "limit {limit}");
            assert_eq!(next, rows.last().filter(|_| more).map(|e| e.id));
        }
        for limit in [-1, 201] {
            let f = Filter {
                limit,
                ..Default::default()
            };
            let e = s.list(&actor(), f).await.unwrap_err();
            assert_eq!(e.to_string(), "page size must be 1 to 200");
        }
        assert_eq!(s.prune().await.unwrap(), 3);
    }
}
