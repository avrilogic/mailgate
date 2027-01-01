//! The use cases with reports.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::kernel::{
    self, Actor, Clock, Duration, Ids, Record, Result, Spawn, Time, Uuid, Warn, refusal, to_end,
};

use super::{
    Inbox, MAX_BROWSER, Meta, Report, Sent, Status, Store, Target, Ticket, Update, Upstream,
    UpstreamSettings,
};

const PER_HOUR: usize = 10;
/// The most tickets the outpost is asked about at once.
const AT_ONCE: usize = 100;

/// When somebody, or an agent, sent their last reports.
#[derive(Clone, Default)]
pub struct Recent(Arc<Mutex<HashMap<Uuid, Vec<Time>>>>);

/// Hears that a person's report got an answer: the account and the ticket.
pub type Replied = Arc<dyn Fn(Uuid, &str) + Send + Sync>;

/// Checks, sends, and follows what becomes of it.
#[derive(Clone)]
pub struct Service {
    /// None if no postgate of the operator is configured.
    pub inbox: Option<Arc<dyn Inbox>>,
    /// None unless the operator turned reports to the author on.
    pub upstream: Option<Arc<dyn Upstream>>,
    pub upstream_settings: UpstreamSettings,
    /// The version of mailgate.
    pub version: String,
    pub store: Arc<dyn Store>,
    pub replied: Option<Replied>,
    /// Records what agents report.
    pub audit: Arc<dyn Record>,
    pub recent: Recent,
    pub now: Clock,
    pub new_id: Ids,
    pub spawn: Spawn,
    pub warn: Warn,
}

pub(super) fn not_set_up() -> kernel::Error {
    let msg = "reports are not set up on this server";
    refusal(kernel::Kind::Precondition, msg)
}

impl Service {
    /// Where this actor may send reports; none means no button.
    pub fn targets(&self, actor: &Actor) -> Vec<Target> {
        let author = self.upstream.is_some() && self.upstream_settings.may_report(actor);
        let open = [
            (Target::Operator, self.inbox.is_some()),
            (Target::Author, author),
        ];
        let open = open.iter().filter(|(_, open)| *open && !actor.agent());
        open.map(|(target, _)| *target).collect()
    }

    /// Keeps one person, or one agent, to so many reports an hour.
    pub(super) fn allow(&self, who: Uuid) -> Result<()> {
        let now = (self.now)();
        let mut recent = self.recent.0.lock().unwrap_or_else(|e| e.into_inner());
        let sent = recent.entry(who).or_default();
        sent.retain(|at| now - *at < Duration::HOUR);
        if sent.len() >= PER_HOUR {
            return Err(refusal(
                kernel::Kind::Exhausted,
                format!("at most {PER_HOUR} reports an hour; try again later"),
            ));
        }
        sent.push(now);
        Ok(())
    }

    /// Sends a report of a signed-in person and returns its number.
    pub async fn submit(&self, actor: &Actor, to: Target, r: Report, browser: &str) -> Result<i32> {
        if !self.targets(actor).contains(&to) {
            return Err(match to {
                Target::Operator => not_set_up(),
                Target::Author => refusal(
                    kernel::Kind::Forbidden,
                    "reports to the author of mailgate are not allowed for you on this installation",
                ),
            });
        }
        let mut r = r.clean()?;
        self.allow(actor.id)?;
        let mut meta = Meta {
            request_id: (self.new_id)().to_string(),
            app_version: self.version.clone(),
            ..Meta::default()
        };
        match to {
            Target::Operator => {
                meta.reporter = Some(actor.id);
                meta.browser = browser[..browser.floor_char_boundary(MAX_BROWSER)].to_owned();
            }
            // Nothing about the person goes to the author: no id, no browser.
            Target::Author => r.contact.clear(),
        }
        let (s, actor) = (self.clone(), actor.clone());
        to_end(self.spawn, async move {
            let ticket = match (to, &s.inbox, &s.upstream) {
                (Target::Operator, Some(inbox), _) => inbox.submit(&r, &meta).await?,
                (Target::Author, _, Some(author)) => {
                    let told = s.upstream_settings.told();
                    author.submit(&r, &meta, &told).await?
                }
                _ => return Err(not_set_up()),
            };
            Ok(s.keep(&actor, to, r, ticket).await)
        })
        .await
    }

    /// Keeps what was sent, so that the person can follow it. Returns its
    /// number.
    pub(super) async fn keep(&self, actor: &Actor, to: Target, r: Report, t: Ticket) -> i32 {
        let now = (self.now)();
        if !t.id.is_empty() {
            let sent = Sent {
                id: (self.new_id)(),
                account_id: actor.id,
                target: to,
                ticket_id: t.id,
                number: t.number,
                title: r.title,
                status: Status::New,
                issue_url: String::new(),
                replies: Vec::new(),
                created_at: now,
                updated_at: now,
            };
            if let Err(e) = self.store.insert(&sent).await {
                (self.warn)(&format!("sent report not kept: {e}"));
            }
        }
        t.number
    }

    /// Lists the actor's reports, newest first.
    pub async fn mine(&self, actor: &Actor) -> Result<Vec<Sent>> {
        self.store.list(actor).await
    }

    /// Takes over what happened in postgate since the last time: the operator's
    /// feed and, with `author`, the state of open reports at the author's
    /// outpost.
    pub async fn sync(&self, author: bool) -> Result<()> {
        if let Some(inbox) = &self.inbox {
            let mut cursor = self.store.cursor().await?;
            loop {
                let (updates, next) = inbox.updates(cursor).await?;
                for u in &updates {
                    self.apply(Target::Operator, u).await;
                }
                if next == cursor || updates.is_empty() {
                    break;
                }
                cursor = next;
                self.store.save_cursor(cursor).await?;
            }
        }
        if let Some(upstream) = self.upstream.as_ref().filter(|_| author) {
            for tickets in self.store.open(Target::Author).await?.chunks(AT_ONCE) {
                for u in &upstream.states(tickets).await? {
                    self.apply(Target::Author, u).await;
                }
            }
        }
        Ok(())
    }

    async fn apply(&self, to: Target, u: &Update) {
        match (self.store.apply(to, u, (self.now)()).await, &self.replied) {
            (Ok(Some(account)), Some(replied)) => replied(account, &u.ticket_id),
            (Ok(_), _) => {}
            (Err(e), _) => {
                let ticket = &u.ticket_id;
                (self.warn)(&format!("report update of ticket {ticket} not kept: {e}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::kernel::{Error, async_trait, fault};
    use crate::report::{Info, Kind, Role, Told, parse_info};

    use super::*;

    /// Both inboxes, the store and the log of actions in one.
    #[derive(Default)]
    struct World {
        got: Mutex<Vec<(Report, Meta, Option<Told>)>>,
        kept: Mutex<Vec<Sent>>,
        applied: Mutex<Vec<(Target, String)>>,
        cursor: Mutex<i64>,
        asked: Mutex<Vec<usize>>,
        recorded: Mutex<Vec<(String, Option<kernel::Kind>)>>,
    }

    impl World {
        fn last(&self) -> (Report, Meta, Option<Told>) {
            self.got.lock().unwrap().last().unwrap().clone()
        }
    }

    fn ticket(id: &str) -> Update {
        Update {
            ticket_id: id.into(),
            ..Update::default()
        }
    }

    #[async_trait]
    impl Inbox for World {
        async fn submit(&self, r: &Report, m: &Meta) -> Result<Ticket> {
            self.got.lock().unwrap().push((r.clone(), m.clone(), None));
            Ok(Ticket {
                id: "t1".into(),
                number: 1,
            })
        }
        /// Two pages, of which the second leads no further.
        async fn updates(&self, after: i64) -> Result<(Vec<Update>, i64)> {
            Ok(match after {
                0 => (vec![ticket("answered"), ticket("broken")], 7),
                _ => (vec![ticket("quiet")], 7),
            })
        }
    }

    #[async_trait]
    impl Upstream for World {
        async fn submit(&self, r: &Report, m: &Meta, told: &Told) -> Result<Ticket> {
            let got = (r.clone(), m.clone(), Some(told.clone()));
            self.got.lock().unwrap().push(got);
            Ok(Ticket {
                id: "t2".into(),
                number: 2,
            })
        }
        async fn states(&self, tickets: &[String]) -> Result<Vec<Update>> {
            self.asked.lock().unwrap().push(tickets.len());
            Ok(Vec::new())
        }
    }

    #[async_trait]
    impl Store for World {
        async fn insert(&self, s: &Sent) -> Result<()> {
            self.kept.lock().unwrap().push(s.clone());
            Ok(())
        }
        async fn list(&self, _: &Actor) -> Result<Vec<Sent>> {
            Ok(self.kept.lock().unwrap().clone())
        }
        async fn open(&self, _: Target) -> Result<Vec<String>> {
            Ok(vec![String::new(); 130])
        }
        async fn apply(&self, target: Target, u: &Update, _: Time) -> Result<Option<Uuid>> {
            let id = u.ticket_id.clone();
            self.applied.lock().unwrap().push((target, id));
            match u.ticket_id.as_str() {
                "answered" => Ok(Some(USER)),
                "broken" => Err(fault("the database is away")),
                _ => Ok(None),
            }
        }
        async fn cursor(&self) -> Result<i64> {
            Ok(*self.cursor.lock().unwrap())
        }
        async fn save_cursor(&self, cursor: i64) -> Result<()> {
            *self.cursor.lock().unwrap() = cursor;
            Ok(())
        }
    }

    #[async_trait]
    impl Record for World {
        async fn record(
            &self,
            _: &Actor,
            action: &str,
            _: Option<Uuid>,
            object: &str,
            failure: Option<&Error>,
        ) {
            let line = (format!("{action} {object}"), failure.and_then(Error::kind));
            self.recorded.lock().unwrap().push(line);
        }
    }

    const USER: Uuid = Uuid::from_u128(1);

    fn actor(id: u128, admin: bool, connection: Option<u128>) -> Actor {
        Actor {
            id: Uuid::from_u128(id),
            admin,
            connection: connection.map(Uuid::from_u128),
            ..Actor::default()
        }
    }

    fn service(world: &Arc<World>) -> Service {
        Service {
            inbox: Some(world.clone()),
            upstream: Some(world.clone()),
            upstream_settings: UpstreamSettings {
                reporters: Role::Admins,
                info: vec![
                    (Info::Version, "1.0".into()),
                    (Info::Instance, String::new()),
                ],
            },
            version: "1.0".into(),
            store: world.clone(),
            replied: None,
            audit: world.clone(),
            recent: Recent::default(),
            now: || Time::UNIX_EPOCH,
            new_id: || Uuid::from_u128(9),
            spawn: |work| {
                tokio::spawn(work);
            },
            warn: |_| {},
        }
    }

    fn report(kind: Option<Kind>, title: &str, text: &str) -> Report {
        Report {
            kind,
            title: title.into(),
            text: text.into(),
            ..Report::default()
        }
    }

    #[tokio::test]
    async fn targets() {
        let world = Arc::new(World::default());
        let mut s = service(&world);
        let (user, admin, agent) = (
            actor(1, false, None),
            actor(2, true, None),
            actor(1, true, Some(3)),
        );
        assert_eq!(s.targets(&user), [Target::Operator]);
        assert_eq!(s.targets(&admin), [Target::Operator, Target::Author]);
        assert_eq!(s.targets(&agent), []);

        let r = Report {
            contact: " Anna ".into(),
            page: "é".repeat(600),
            ..report(Some(Kind::Bug), " It  does\nnot work ", " y ")
        };
        let no = s.submit(&user, Target::Author, r.clone(), "UA").await;
        assert!(no.unwrap_err().is(kernel::Kind::Forbidden));
        let to_author = s.submit(&admin, Target::Author, r.clone(), "UA").await;
        assert_eq!(to_author.unwrap(), 2);
        let (sent, meta, told) = world.last();
        assert_eq!((sent.contact.as_str(), sent.text.as_str()), ("", "y"));
        assert_eq!(
            (sent.title.as_str(), sent.page.len()),
            ("It does not work", 1000)
        );
        assert_eq!((meta.reporter, meta.browser.as_str()), (None, ""));
        assert_eq!(told.unwrap(), Told::from([("version", "1.0".into())]));

        let browser = "x".repeat(600);
        let to_operator = s.submit(&user, Target::Operator, r.clone(), &browser).await;
        assert_eq!(to_operator.unwrap(), 1);
        let (sent, meta, _) = world.last();
        assert_eq!((sent.contact.as_str(), meta.browser.len()), ("Anna", 500));
        assert_eq!((meta.reporter, meta.agent), (Some(USER), false));
        let kept = s.mine(&user).await.unwrap();
        let kept = kept.iter().map(|k| (k.target, k.ticket_id.as_str()));
        let all = [(Target::Author, "t2"), (Target::Operator, "t1")];
        assert!(kept.eq(all));

        s.upstream_settings.reporters = Role::Users;
        assert_eq!(s.targets(&user).len(), 2);
        s.inbox = None;
        let no = s.submit(&user, Target::Operator, r, "").await;
        assert!(no.unwrap_err().is(kernel::Kind::Precondition));
        assert!(!s.from_agents());
    }

    #[tokio::test]
    async fn what_agents_send() {
        let world = Arc::new(World::default());
        let mut s = service(&world);
        let agent = actor(1, false, Some(3));
        let id = "0193c1a0-7b1c-7def-8123-456789abcdef";
        let r = Report {
            tool: " get_message ".into(),
            contact: "x".into(),
            page: "x".into(),
            ..report(
                Some(Kind::Bug),
                "get_message fails",
                &format!(
                    "Draft {id} from Anna <anna@friends.test>, token ABCDEFGHIJKLMNOPQRSTUVWXYZ, key pgk_{}.",
                    "a1".repeat(20)
                ),
            )
        };
        s.submit_from_agent(&agent, r.clone(), " 1 ").await.unwrap();
        let (sent, first, _) = world.last();
        assert_eq!(
            sent.text,
            format!("Draft {id} from Anna <[address removed]>, token [removed], key [removed].")
        );
        let rest = (&*sent.tool, &*sent.contact, &*sent.page);
        assert_eq!(rest, ("get_message", "", ""));
        assert_eq!((first.agent, first.reporter), (true, Some(USER)));

        // The same id again is the same request, somebody else's is not.
        s.submit_from_agent(&agent, r.clone(), "1").await.unwrap();
        assert_eq!(world.last().1, first);
        assert_eq!(first.request_id.len(), 64);
        let other = actor(2, false, Some(4));
        s.submit_from_agent(&other, r.clone(), "1").await.unwrap();
        assert_ne!(world.last().1.request_id, first.request_id);

        let long = |tool: &str| Report {
            tool: tool.into(),
            ..report(Some(Kind::Bug), "x", "y")
        };
        for (name, bad, id) in [
            ("kind", report(Some(Kind::Question), "x", "y"), ""),
            ("no kind", report(None, "x", "y"), ""),
            ("title", report(Some(Kind::Bug), "", "y"), ""),
            ("text", report(Some(Kind::Bug), "x", " "), ""),
            ("tool", long(&"a b ".repeat(50)), ""),
            ("request id", long(""), &*"1".repeat(65)),
        ] {
            let e = s.submit_from_agent(&agent, bad, id).await.unwrap_err();
            assert!(e.is(kernel::Kind::Invalid), "{name}: {e}");
        }
        for _ in 2..PER_HOUR {
            s.submit_from_agent(&agent, r.clone(), "").await.unwrap();
        }
        let e = s.submit_from_agent(&agent, r.clone(), "").await;
        assert!(e.unwrap_err().is(kernel::Kind::Exhausted));
        let line = (
            "report_issue get_message".into(),
            Some(kernel::Kind::Exhausted),
        );
        assert_eq!(*world.recorded.lock().unwrap().last().unwrap(), line);
        // The person can still report.
        let person = actor(1, false, None);
        s.submit(
            &person,
            Target::Operator,
            report(Some(Kind::Bug), "x", "y"),
            "",
        )
        .await
        .unwrap();
        // Without an operator's inbox nothing goes to the author.
        s.inbox = None;
        let e = s.submit_from_agent(&agent, r, "").await.unwrap_err();
        assert!(e.is(kernel::Kind::Precondition));
    }

    #[tokio::test]
    async fn answers_come_back() {
        let world = Arc::new(World::default());
        let heard = Arc::new(Mutex::new(Vec::new()));
        let mut s = service(&world);
        let hears = heard.clone();
        s.replied = Some(Arc::new(move |account, ticket| {
            hears.lock().unwrap().push((account, ticket.to_owned()));
        }));
        s.sync(false).await.unwrap();
        assert_eq!(*world.cursor.lock().unwrap(), 7);
        let applied: Vec<_> = ["answered", "broken", "quiet"]
            .map(|t| (Target::Operator, t.to_owned()))
            .into();
        assert_eq!(*world.applied.lock().unwrap(), applied);
        assert_eq!(*heard.lock().unwrap(), [(USER, "answered".to_owned())]);
        assert!(world.asked.lock().unwrap().is_empty());
        s.sync(true).await.unwrap();
        assert_eq!(*world.asked.lock().unwrap(), [100, 30]);
    }

    #[test]
    fn what_goes_along() {
        let all = parse_info(" Version,,platform ").unwrap();
        assert_eq!(all, [Info::Version, Info::Platform]);
        let e = parse_info("version,Name").unwrap_err().to_string();
        assert!(e.starts_with(r#"unknown upstream info "name"; use"#), "{e}");
    }
}
