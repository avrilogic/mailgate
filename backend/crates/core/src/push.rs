//! Tells people on their devices that a draft waits for them (Web Push). A
//! subscription belongs to one person; the push service of their browser
//! delivers the notification.

use std::sync::Arc;

use url::Url;

use crate::kernel::{
    Actor, Clock, Error, Ids, Kind, Result, Time, Uuid, Warn, async_trait, refusal,
};

/// Hosts of the browsers' push services; a dot in front stands for all below.
/// Endpoints elsewhere are refused, so nobody makes mailgate post to an address
/// of their choice.
const SERVICES: [&str; 5] = [
    "fcm.googleapis.com",
    "updates.push.services.mozilla.com",
    "push.services.mozilla.com",
    ".push.apple.com",
    ".notify.windows.com",
];

const MAX_PER_ACCOUNT: i64 = 20;

/// One device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subscription {
    pub id: Uuid,
    pub account_id: Uuid,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub user_agent: String,
    pub created_at: Time,
}

/// What a browser hands over to be reached.
#[derive(Clone, Debug, Default)]
pub struct Browser {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub user_agent: String,
}

impl Subscription {
    /// Checks what a browser handed over.
    pub fn new(id: Uuid, actor: &Actor, mut b: Browser, now: Time) -> Result<Subscription> {
        if actor.agent() {
            return Err(refusal(
                Kind::Forbidden,
                "only a person can subscribe a device",
            ));
        }
        if b.endpoint.len() > 1000 || !known(&b.endpoint) {
            return Err(refusal(
                Kind::Invalid,
                "this browser's push service is not supported",
            ));
        }
        if b.p256dh.is_empty() || b.auth.is_empty() || b.p256dh.len() > 200 || b.auth.len() > 100 {
            return Err(refusal(Kind::Invalid, "the subscription keys are missing"));
        }
        b.user_agent.truncate(b.user_agent.floor_char_boundary(200));
        Ok(Subscription {
            id,
            account_id: actor.id,
            endpoint: b.endpoint,
            p256dh: b.p256dh,
            auth: b.auth,
            user_agent: b.user_agent,
            created_at: now,
        })
    }
}

fn known(endpoint: &str) -> bool {
    let Ok(url) = Url::parse(endpoint) else {
        return false;
    };
    let host = url.host_str().unwrap_or_default();
    url.scheme() == "https"
        && SERVICES
            .iter()
            .any(|s| host == *s || s.starts_with('.') && host.ends_with(s))
}

/// What a notification shows; the service worker of the web app reads it.
#[derive(Clone, Debug, Default)]
pub struct Message {
    pub title: String,
    pub body: String,
    /// The page a click opens.
    pub url: String,
    /// Takes the place of an older notification with the same tag.
    pub tag: String,
    /// The draft and its version that the notification offers to approve.
    pub draft: Option<(Uuid, i64)>,
}

/// Keeps subscriptions.
#[async_trait]
pub trait Store: Send + Sync {
    /// Adds or replaces the subscription of an endpoint, and keeps only the
    /// newest `most` of the account.
    async fn save(&self, s: &Subscription, most: i64) -> Result<()>;
    /// Forgets the actor's own subscription of an endpoint.
    async fn delete(&self, actor: &Actor, endpoint: &str) -> Result<()>;
    async fn for_account(&self, account: Uuid) -> Result<Vec<Subscription>>;
    /// Deletes a subscription the push service no longer knows.
    async fn gone(&self, id: Uuid) -> Result<()>;
}

/// Knows whether an account is active; another module keeps them.
#[async_trait]
pub trait Accounts: Send + Sync {
    async fn active(&self, id: Uuid) -> Result<bool>;
}

/// What a push service said to a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Taken,
    /// The endpoint no longer exists.
    Gone,
}

/// Delivers to a push service.
#[async_trait]
pub trait Sender: Send + Sync {
    async fn send(&self, s: &Subscription, m: &Message) -> Result<Delivery>;
    /// The VAPID public key, which browsers subscribe with.
    fn public_key(&self) -> &str;
}

/// Holds the use cases.
#[derive(Clone)]
pub struct Service {
    pub store: Arc<dyn Store>,
    pub accounts: Arc<dyn Accounts>,
    /// None if push is not set up.
    pub sender: Option<Arc<dyn Sender>>,
    pub now: Clock,
    pub new_id: Ids,
    pub warn: Warn,
}

fn not_set_up() -> Error {
    refusal(Kind::Precondition, "push is not set up on this server")
}

impl Service {
    /// Whether push is set up.
    pub fn enabled(&self) -> bool {
        self.sender.is_some()
    }

    /// The key a browser subscribes with; empty if push is not set up.
    pub fn key(&self) -> &str {
        self.sender.as_ref().map_or("", |s| s.public_key())
    }

    /// Stores a device.
    pub async fn subscribe(&self, actor: &Actor, browser: Browser) -> Result<()> {
        if !self.enabled() {
            return Err(not_set_up());
        }
        let s = Subscription::new((self.new_id)(), actor, browser, (self.now)())?;
        self.store.save(&s, MAX_PER_ACCOUNT).await
    }

    /// Forgets a device.
    pub async fn unsubscribe(&self, actor: &Actor, endpoint: &str) -> Result<()> {
        self.store.delete(actor, endpoint).await
    }

    /// Shows the person on their devices that it works; returns how many got it.
    pub async fn test(&self, actor: &Actor) -> Result<usize> {
        if !self.enabled() {
            return Err(not_set_up());
        }
        let message = Message {
            title: "mailgate".into(),
            body: "Notifications work on this device.".into(),
            url: "/drafts".into(),
            tag: "test".into(),
            draft: None,
        };
        Ok(self.notify(actor.id, &message).await)
    }

    /// Sends to every device of an account and returns how many got it. The
    /// devices of a disabled account stay subscribed and hear from us again
    /// once it is enabled. Failures only go to the log; a notification is a
    /// courtesy, the outbox is the record.
    pub async fn notify(&self, account: Uuid, m: &Message) -> usize {
        let Some(sender) = &self.sender else {
            return 0;
        };
        let devices = async {
            match self.accounts.active(account).await? {
                true => self.store.for_account(account).await,
                false => Ok(Vec::new()),
            }
        };
        let devices = devices.await.unwrap_or_else(|e| {
            (self.warn)(&format!("push: devices not read: {e}"));
            Vec::new()
        });
        let mut sent = 0;
        for s in &devices {
            match sender.send(s, m).await {
                Ok(Delivery::Taken) => sent += 1,
                // If it stays, the next message finds it gone again.
                Ok(Delivery::Gone) => _ = self.store.gone(s.id).await,
                Err(e) => (self.warn)(&format!("push not delivered: {e}")),
            }
        }
        sent
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use crate::kernel::fault;

    use super::*;

    fn browser(endpoint: &str) -> Browser {
        Browser {
            endpoint: endpoint.into(),
            p256dh: "k".into(),
            auth: "a".into(),
            user_agent: "é".repeat(150),
        }
    }

    fn actor(connection: Option<Uuid>) -> Actor {
        Actor {
            id: Uuid::from_u128(1),
            connection,
            ..Default::default()
        }
    }

    #[test]
    fn who_may_subscribe_what() {
        let (id, now) = (Uuid::from_u128(2), Time::UNIX_EPOCH);
        let check = |endpoint: &str| Subscription::new(id, &actor(None), browser(endpoint), now);
        for good in [
            "https://fcm.googleapis.com/fcm/send/x",
            "https://web.push.apple.com/abc",
            "https://wns2-db5p.notify.windows.com/w/?token=x",
            "https://updates.push.services.mozilla.com/wpush/v2/x",
        ] {
            assert_eq!(check(good).unwrap().user_agent, "é".repeat(100), "{good}");
        }
        for bad in [
            "",
            "http://fcm.googleapis.com/x",
            "https://evil.test/x",
            "https://127.0.0.1/x",
            "https://fcm.googleapis.com.evil.test/x",
            "https://evil.test\\.push.apple.com/x",
            "https://evilpush.apple.com/x",
            &format!("https://web.push.apple.com/{}", "a".repeat(1000)),
        ] {
            assert!(check(bad).unwrap_err().is(Kind::Invalid), "{bad}");
        }
        let agent = actor(Some(Uuid::from_u128(3)));
        let good = browser("https://web.push.apple.com/abc");
        let e = Subscription::new(id, &agent, good.clone(), now).unwrap_err();
        assert!(e.is(Kind::Forbidden));
        let keyless = Browser {
            auth: String::new(),
            ..good
        };
        let e = Subscription::new(id, &actor(None), keyless, now).unwrap_err();
        assert!(e.is(Kind::Invalid));
    }

    /// Everything around the service: three devices, of which one is gone and
    /// one cannot be reached.
    #[derive(Default)]
    struct World {
        disabled: bool,
        forgotten: Mutex<Vec<Uuid>>,
    }

    #[async_trait]
    impl Store for World {
        async fn save(&self, _: &Subscription, _: i64) -> Result<()> {
            Ok(())
        }
        async fn delete(&self, _: &Actor, _: &str) -> Result<()> {
            Ok(())
        }
        async fn for_account(&self, _: Uuid) -> Result<Vec<Subscription>> {
            let device = |id| {
                let endpoint = browser("https://web.push.apple.com/abc");
                Subscription::new(
                    Uuid::from_u128(id),
                    &actor(None),
                    endpoint,
                    Time::UNIX_EPOCH,
                )
            };
            (1..=3).map(device).collect()
        }
        async fn gone(&self, id: Uuid) -> Result<()> {
            self.forgotten.lock().unwrap().push(id);
            Ok(())
        }
    }

    #[async_trait]
    impl Accounts for World {
        async fn active(&self, _: Uuid) -> Result<bool> {
            Ok(!self.disabled)
        }
    }

    #[async_trait]
    impl Sender for World {
        async fn send(&self, s: &Subscription, _: &Message) -> Result<Delivery> {
            match s.id.as_u128() {
                1 => Ok(Delivery::Taken),
                2 => Ok(Delivery::Gone),
                _ => Err(fault("away")),
            }
        }
        fn public_key(&self) -> &str {
            "key"
        }
    }

    fn service(world: &Arc<World>) -> Service {
        Service {
            store: world.clone(),
            accounts: world.clone(),
            sender: Some(world.clone()),
            now: || Time::UNIX_EPOCH,
            new_id: || Uuid::from_u128(9),
            warn: |_| {},
        }
    }

    #[tokio::test]
    async fn every_device_hears_of_it() {
        let world = Arc::new(World::default());
        let mut s = service(&world);
        assert_eq!(s.test(&actor(None)).await.unwrap(), 1);
        assert_eq!(*world.forgotten.lock().unwrap(), [Uuid::from_u128(2)]);
        assert_eq!(s.key(), "key");

        s.sender = None;
        assert_eq!((s.key(), s.enabled()), ("", false));
        let e = s.test(&actor(None)).await.unwrap_err();
        assert!(e.is(Kind::Precondition));
        let good = browser("https://web.push.apple.com/abc");
        let e = s.subscribe(&actor(None), good).await.unwrap_err();
        assert!(e.is(Kind::Precondition));

        let disabled = Arc::new(World {
            disabled: true,
            ..Default::default()
        });
        assert_eq!(service(&disabled).test(&actor(None)).await.unwrap(), 0);
        assert!(disabled.forgotten.lock().unwrap().is_empty());
    }
}
