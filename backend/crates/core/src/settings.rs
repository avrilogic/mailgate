//! What an admin sets for the whole installation. The server's configuration
//! gives the defaults; what is set here counts more, and at once.

use std::sync::Arc;

use crate::kernel::{
    Actor, Clock, Kind, Record, Result, Spawn, Time, async_trait, refusal, to_end,
};

/// Keeps a message in memory and within the time for sending.
const MOST_ATTACHMENT_MB: i32 = 100;
const MOST_LINK_GB: i32 = 100;
const MOST_DAYS: i32 = 365;
const MOST_SPACE_GB: i32 = 10_000;

/// The settings. Zero means: not set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Values {
    /// The largest file inside a mail.
    pub max_attachment_mb: i32,
    /// Sends larger files as a download link. The rest counts for those.
    pub share_links: bool,
    pub max_link_gb: i32,
    /// How long a file is there.
    pub keep_days: i32,
    /// How long after its first complete download.
    pub keep_after_days: i32,
    /// What all of them may take together.
    pub space_gb: i32,
}

/// Count for files behind links unless an admin sets something else. The
/// switch itself is off: whoever runs mailgate decides whether it serves files
/// to strangers.
const LINK_DEFAULTS: Values = Values {
    max_attachment_mb: 0,
    share_links: false,
    max_link_gb: 2,
    keep_days: 30,
    keep_after_days: 7,
    space_gb: 20,
};

impl Values {
    fn check(&self) -> Result<()> {
        let (mail, link, space) = (self.max_attachment_mb, self.max_link_gb, self.space_gb);
        let (keep, after) = (self.keep_days, self.keep_after_days);
        for (value, most, unit, what) in [
            (mail, MOST_ATTACHMENT_MB, "MB", "the largest attachment"),
            (link, MOST_LINK_GB, "GB", "the largest file behind a link"),
            (keep, MOST_DAYS, "days", "the time a file is kept"),
            (
                after,
                MOST_DAYS,
                "days",
                "the time a file is kept after its download",
            ),
            (
                space,
                MOST_SPACE_GB,
                "GB",
                "the space for files behind links",
            ),
        ] {
            if !(0..=most).contains(&value) {
                let words = format!("{what} must be 1 to {most} {unit}");
                return Err(refusal(Kind::Invalid, words));
            }
        }
        Ok(())
    }

    /// Fills in what is not set.
    fn or(self, d: Values) -> Values {
        let or = |set: i32, default: i32| if set == 0 { default } else { set };
        Values {
            max_attachment_mb: or(self.max_attachment_mb, d.max_attachment_mb),
            share_links: self.share_links,
            max_link_gb: or(self.max_link_gb, d.max_link_gb),
            keep_days: or(self.keep_days, d.keep_days),
            keep_after_days: or(self.keep_after_days, d.keep_after_days),
            space_gb: or(self.space_gb, d.space_gb),
        }
    }
}

/// What is stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Data {
    /// 0 as long as nobody set anything.
    pub version: i64,
    pub chosen: Values,
    pub updated_at: Option<Time>,
}

/// The defaults and what an admin chose instead.
#[derive(Clone, Debug)]
pub struct Settings {
    data: Data,
    defaults: Values,
    can_share: bool,
}

impl Settings {
    /// Puts them together. `can_share`: the server has a folder for files.
    pub fn restore(data: Data, defaults: Values, can_share: bool) -> Settings {
        Settings {
            data,
            defaults,
            can_share,
        }
    }

    /// Whether files can go out as links at all.
    pub fn can_share(&self) -> bool {
        self.can_share
    }

    /// What is stored.
    pub fn data(&self) -> &Data {
        &self.data
    }

    /// The values of the server's configuration.
    pub fn defaults(&self) -> Values {
        self.defaults
    }

    /// The values that count.
    pub fn effective(&self) -> Values {
        let v = self.data.chosen.or(self.defaults);
        Values {
            share_links: v.share_links && self.can_share,
            ..v
        }
    }

    /// Replaces what was chosen. Only an admin may, never an agent.
    pub fn change(&mut self, actor: &Actor, v: Values, now: Time) -> Result<()> {
        may_manage(actor)?;
        v.check()?;
        if v.share_links && !self.can_share {
            return Err(refusal(
                Kind::Precondition,
                "the server has no folder for files; set MAILGATE_FILES_DIR first",
            ));
        }
        let all = v.or(self.defaults);
        if all.max_link_gb > all.space_gb {
            return Err(refusal(
                Kind::Invalid,
                format!(
                    "a file of {} GB does not fit into {} GB for all files",
                    all.max_link_gb, all.space_gb
                ),
            ));
        }
        (self.data.chosen, self.data.updated_at) = (v, Some(now));
        Ok(())
    }
}

/// Who sees and changes how the installation is set up.
pub fn may_manage(actor: &Actor) -> Result<()> {
    match actor.admin && !actor.agent() {
        true => Ok(()),
        false => Err(refusal(Kind::Forbidden, "only an admin can do this")),
    }
}

/// Keeps the settings. They belong to nobody, so there is no actor.
#[async_trait]
pub trait Store: Send + Sync {
    /// Empty data if nothing was ever set.
    async fn get(&self) -> Result<Data>;
    /// Writes `d` if the stored version is still `d.version`, otherwise
    /// `Kind::Conflict`, and returns it with the new version.
    async fn save(&self, d: Data) -> Result<Data>;
}

/// Holds the use cases.
#[derive(Clone)]
pub struct Service {
    store: Arc<dyn Store>,
    audit: Arc<dyn Record>,
    now: Clock,
    spawn: Spawn,
    defaults: Values,
    can_share: bool,
}

impl Service {
    /// Checks the defaults; one that is missing or out of range is an error of
    /// the server's configuration. `can_share`: the server has a folder for
    /// files.
    pub fn new(
        store: Arc<dyn Store>,
        audit: Arc<dyn Record>,
        now: Clock,
        spawn: Spawn,
        defaults: Values,
        can_share: bool,
    ) -> Result<Service> {
        if defaults.max_attachment_mb == 0 {
            return Err(refusal(
                Kind::Invalid,
                format!("the largest attachment must be 1 to {MOST_ATTACHMENT_MB} MB"),
            ));
        }
        defaults.check()?;
        Ok(Service {
            store,
            audit,
            now,
            spawn,
            defaults: defaults.or(LINK_DEFAULTS),
            can_share,
        })
    }

    /// The settings, for the parts of mailgate that follow them.
    pub async fn get(&self) -> Result<Settings> {
        let data = self.store.get().await?;
        Ok(Settings::restore(data, self.defaults, self.can_share))
    }

    /// Sets new values. `version` is the one the admin saw.
    pub async fn change(&self, actor: &Actor, version: i64, v: Values) -> Result<Settings> {
        let (me, actor) = (self.clone(), actor.clone());
        to_end(self.spawn, async move {
            let done = me.save(&actor, version, v).await;
            me.audit
                .record(&actor, "settings.update", None, "", done.as_ref().err())
                .await;
            done
        })
        .await
    }

    async fn save(&self, actor: &Actor, version: i64, v: Values) -> Result<Settings> {
        let mut s = self.get().await?;
        s.change(actor, v, (self.now)())?;
        s.data.version = version;
        s.data = self.store.save(s.data).await?;
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use time::macros::datetime;

    use crate::kernel::{Error, Uuid};

    use super::*;

    const NOW: Time = datetime!(2026-12-29 12:00 UTC);
    const DEFAULTS: Values = Values {
        max_attachment_mb: 15,
        ..LINK_DEFAULTS
    };
    const NONE: Values = Values {
        max_attachment_mb: 0,
        share_links: false,
        max_link_gb: 0,
        keep_days: 0,
        keep_after_days: 0,
        space_gb: 0,
    };

    fn admin() -> Actor {
        Actor {
            admin: true,
            ..Default::default()
        }
    }

    fn mb(max_attachment_mb: i32) -> Values {
        Values {
            max_attachment_mb,
            ..NONE
        }
    }

    #[test]
    fn who_changes_them() {
        let agent = Actor {
            connection: Some(Uuid::from_u128(1)),
            ..admin()
        };
        for actor in [Actor::default(), agent] {
            let mut s = Settings::restore(Data::default(), DEFAULTS, false);
            let e = s.change(&actor, mb(20), NOW).unwrap_err();
            assert!(e.is(Kind::Forbidden), "{actor:?}: {e}");
        }
    }

    #[test]
    fn chosen_before_default() {
        let mut s = Settings::restore(Data::default(), DEFAULTS, true);
        assert_eq!(s.effective(), DEFAULTS, "links are off");
        s.change(&admin(), mb(40), NOW).unwrap();
        assert_eq!(s.effective().max_attachment_mb, 40);
        s.change(&admin(), NONE, NOW).unwrap();
        assert_eq!(s.effective().max_attachment_mb, 15);

        let chosen = Values {
            share_links: true,
            max_link_gb: 1,
            keep_days: 14,
            ..NONE
        };
        s.change(&admin(), chosen, NOW).unwrap();
        let want = Values {
            max_attachment_mb: 15,
            keep_after_days: 7,
            space_gb: 20,
            ..chosen
        };
        assert_eq!(s.effective(), want);

        // The folder is gone: what was chosen stays, but does not count.
        let mut s = Settings::restore(*s.data(), DEFAULTS, false);
        assert!(!s.effective().share_links && s.data().chosen.share_links);
        let e = s.change(&admin(), chosen, NOW).unwrap_err();
        assert!(e.is(Kind::Precondition), "{e}");
    }

    #[test]
    fn limits() {
        let mut s = Settings::restore(Data::default(), DEFAULTS, true);
        let link = |max_link_gb, space_gb| Values {
            max_link_gb,
            space_gb,
            ..NONE
        };
        for (bad, says) in [
            (mb(-1), "the largest attachment must be 1 to 100 MB"),
            (mb(101), "the largest attachment must be 1 to 100 MB"),
            (
                link(101, 200),
                "the largest file behind a link must be 1 to 100 GB",
            ),
            (
                Values {
                    keep_days: 366,
                    ..NONE
                },
                "the time a file is kept must be 1 to 365 days",
            ),
            (
                Values {
                    keep_after_days: -1,
                    ..NONE
                },
                "the time a file is kept after its download must be 1 to 365 days",
            ),
            (
                link(0, 10_001),
                "the space for files behind links must be 1 to 10000 GB",
            ),
            // One chosen, the other a default.
            (
                link(21, 0),
                "a file of 21 GB does not fit into 20 GB for all files",
            ),
            (
                link(0, 1),
                "a file of 2 GB does not fit into 1 GB for all files",
            ),
        ] {
            let e = s.change(&admin(), bad, NOW).unwrap_err();
            assert!(e.is(Kind::Invalid), "{e}");
            assert_eq!(e.to_string(), says);
        }
        assert_eq!(*s.data(), Data::default());
    }

    /// Keeps the settings and what was recorded.
    #[derive(Default)]
    struct Fake {
        data: Mutex<Data>,
        recorded: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl Store for Fake {
        async fn get(&self) -> Result<Data> {
            Ok(*self.data.lock().unwrap())
        }

        async fn save(&self, mut d: Data) -> Result<Data> {
            let mut stored = self.data.lock().unwrap();
            if stored.version != d.version {
                return Err(refusal(Kind::Conflict, "changed"));
            }
            d.version += 1;
            *stored = d;
            Ok(d)
        }
    }

    #[async_trait]
    impl Record for Fake {
        async fn record(
            &self,
            _: &Actor,
            action: &str,
            _: Option<Uuid>,
            _: &str,
            e: Option<&Error>,
        ) {
            let line = format!("{action} {}", e.map(Error::to_string).unwrap_or_default());
            self.recorded.lock().unwrap().push(line);
        }
    }

    #[tokio::test]
    async fn service() {
        let fake = Arc::new(Fake::default());
        let new = |defaults| {
            let spawn: Spawn = |work| {
                tokio::spawn(work);
            };
            Service::new(fake.clone(), fake.clone(), || NOW, spawn, defaults, false)
        };
        for bad in [0, -1, 101] {
            let e = new(mb(bad)).err().unwrap();
            let says = "the largest attachment must be 1 to 100 MB";
            assert_eq!(e.to_string(), says, "{bad} MB");
        }

        let s = new(mb(15)).unwrap();
        let first = s.get().await.unwrap();
        assert_eq!((first.data().version, first.defaults()), (0, DEFAULTS));
        let changed = s.change(&admin(), 0, mb(40)).await.unwrap();
        assert_eq!(changed.data().version, 1);
        assert_eq!(changed.data().updated_at, Some(NOW));
        let e = s.change(&admin(), 0, mb(50)).await.unwrap_err();
        assert!(e.is(Kind::Conflict), "{e}");
        let e = s.change(&Actor::default(), 1, mb(50)).await.unwrap_err();
        assert!(e.is(Kind::Forbidden), "{e}");
        assert_eq!(s.get().await.unwrap().effective().max_attachment_mb, 40);
        assert_eq!(
            *fake.recorded.lock().unwrap(),
            [
                "settings.update ",
                "settings.update changed",
                "settings.update only an admin can do this",
            ]
        );
    }
}
