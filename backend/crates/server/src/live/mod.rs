//! Tells open web apps what changed. One process, so a hub in memory is
//! enough: no broker (constitution, principle I). A change is only a hint to
//! read again; nothing is lost if one is dropped.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use mailgate_core::kernel::Uuid;
use tokio::sync::mpsc;

pub mod rpc;

/// What a change is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    Draft,
    Mailbox,
    Connection,
    Audit,
    Report,
}

/// Says that something of an account changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub topic: Topic,
    /// What changed; empty if many.
    pub id: String,
}

/// How many changes wait for a watcher.
const BUFFER: usize = 32;

type Watchers = HashMap<Uuid, Vec<mpsc::Sender<Change>>>;

/// Passes changes to the watchers of each account.
#[derive(Clone, Default)]
pub struct Hub(Arc<Mutex<Watchers>>);

impl Hub {
    fn watchers(&self) -> MutexGuard<'_, Watchers> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The account's changes until the watch is dropped.
    pub fn watch(&self, account: Uuid) -> Watch {
        let (tell, changes) = mpsc::channel(BUFFER);
        self.watchers().entry(account).or_default().push(tell);
        Watch {
            hub: self.clone(),
            account,
            changes,
        }
    }

    /// Tells the account's watchers. A watcher that does not keep up misses
    /// it; the next change or a reload brings it up to date.
    pub fn changed(&self, account: Uuid, topic: Topic, id: &str) {
        for watcher in self.watchers().get(&account).into_iter().flatten() {
            let id = id.to_owned();
            let _ = watcher.try_send(Change { topic, id });
        }
    }
}

/// An open watch.
pub struct Watch {
    hub: Hub,
    account: Uuid,
    changes: mpsc::Receiver<Change>,
}

impl Watch {
    /// Waits for the next change.
    pub async fn next(&mut self) -> Option<Change> {
        self.changes.recv().await
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.changes.close();
        let mut all = self.hub.watchers();
        if let Some(watchers) = all.get_mut(&self.account) {
            watchers.retain(|w| !w.is_closed());
            if watchers.is_empty() {
                all.remove(&self.account);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hub() {
        let hub = Hub::default();
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let (mut one, mut two) = (hub.watch(a), hub.watch(a));
        hub.changed(b, Topic::Draft, "x");
        hub.changed(a, Topic::Draft, "1");
        let change = Change {
            topic: Topic::Draft,
            id: "1".into(),
        };
        for watch in [&mut one, &mut two] {
            assert_eq!(watch.next().await.as_ref(), Some(&change));
            assert!(watch.changes.is_empty(), "a change of another account");
        }
        for _ in 0..BUFFER + 5 {
            hub.changed(a, Topic::Audit, ""); // waits for nobody
        }
        assert_eq!(one.changes.len(), BUFFER);
        drop(one);
        assert_eq!(hub.watchers()[&a].len(), 1);
        drop(two);
        assert!(hub.watchers().is_empty());
    }
}
