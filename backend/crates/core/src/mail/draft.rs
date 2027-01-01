//! Drafts and their way to the outbox.

use crate::kernel::{Actor, Duration, Error, Kind, Result, Time, Uuid, fault, refusal};

use super::mailbox::words;
use super::shared::with_links;
use super::{AttachmentInfo, Decision, Link, Mailbox, SharedFile, address, mime};

/// Where a draft is on its way out.
///
/// ```text
/// draft → waiting → approved → sending → sent
///                 ↘ rejected            ↘ failed
/// ```
///
/// Any change of the content takes it back to `Draft`, so what the owner
/// approved is exactly what is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftState {
    Draft,
    Waiting,
    Approved,
    Sending,
    Sent,
    Rejected,
    Failed,
}

words!(DraftState {
    Draft = "draft",
    Waiting = "waiting",
    Approved = "approved",
    Sending = "sending",
    Sent = "sent",
    Rejected = "rejected",
    Failed = "failed",
});

const MAX_RECIPIENTS: usize = 50;
const MAX_SUBJECT: usize = 500;
const MAX_TEXT: usize = 200_000;
const MAX_NOTE: usize = 500;
const MAX_DRAFT_ERROR: usize = 500;

/// How long a send may take at most. A draft that is `Sending` for longer was
/// cut off; whether it left is unknown, so only the owner may send it again.
pub const STALL_AFTER: Duration = Duration::minutes(5);

/// What is written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Content {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub text: String,
    /// Optional; with it the message carries both, and `text` is what plain
    /// mail programs show.
    pub html: String,
}

fn clean_list(list: &[String], what: &str) -> Result<Vec<String>> {
    let mut out = Vec::with_capacity(list.len());
    for s in list.iter().filter(|s| !s.trim().is_empty()) {
        let a = address(s).map_err(|_| {
            refusal(
                Kind::Invalid,
                format!("{what}: {s:?} is not an e-mail address"),
            )
        })?;
        if !out.contains(&a) {
            out.push(a);
        }
    }
    Ok(out)
}

impl Content {
    fn clean(self) -> Result<Content> {
        let invalid = |msg: String| Err(refusal(Kind::Invalid, msg));
        let c = Content {
            to: clean_list(&self.to, "to")?,
            cc: clean_list(&self.cc, "cc")?,
            bcc: clean_list(&self.bcc, "bcc")?,
            subject: self
                .subject
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            text: self.text,
            html: self.html.trim().to_owned(),
        };
        if c.to.len() + c.cc.len() + c.bcc.len() > MAX_RECIPIENTS {
            return invalid(format!(
                "a draft may have at most {MAX_RECIPIENTS} recipients"
            ));
        }
        if c.subject.chars().count() > MAX_SUBJECT {
            return invalid(format!(
                "the subject may have at most {MAX_SUBJECT} characters"
            ));
        }
        if c.text.chars().count() > MAX_TEXT {
            return invalid(format!(
                "the text must be UTF-8 with at most {MAX_TEXT} characters"
            ));
        }
        if c.html.len() > 2 * MAX_TEXT {
            return invalid(format!(
                "the HTML must be UTF-8 with at most {} bytes",
                2 * MAX_TEXT
            ));
        }
        if !c.html.is_empty() && c.text.trim().is_empty() {
            return invalid("with HTML, give the plain text version in text too; mail programs without HTML show it".into());
        }
        Ok(c)
    }

    /// All addresses the draft goes to.
    pub fn recipients(&self) -> Vec<String> {
        [&self.to[..], &self.cc, &self.bcc].concat()
    }
}

/// Where a draft lies in the Drafts folder; zero if it does not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DraftCopy {
    pub uid: u32,
    pub validity: u32,
}

/// A draft as it is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftData {
    pub id: Uuid,
    pub mailbox_id: Uuid,
    pub account_id: Uuid,
    pub version: i64,
    pub state: DraftState,
    pub content: Content,
    pub in_reply_to: String,
    pub references: Vec<String>,
    /// Stays the same for the life of the draft, so a message sent twice is
    /// recognisable as one.
    pub message_id: String,
    /// The agent that wrote it; none if the owner did.
    pub connection: Option<Uuid>,
    pub decided_at: Option<Time>,
    pub decision_note: String,
    pub attachments: Vec<AttachmentInfo>,
    pub copy: DraftCopy,
    pub copy_error: String,
    pub attempts: i32,
    pub last_error: String,
    pub sending_since: Option<Time>,
    pub sent_at: Option<Time>,
    pub created_at: Time,
    pub updated_at: Time,
}

/// The aggregate.
#[derive(Clone, Debug)]
pub struct Draft(pub(super) DraftData);

/// Ties a draft to the message it answers.
#[derive(Clone, Debug, Default)]
pub struct Reply {
    pub message_id: String,
    pub references: Vec<String>,
}

impl Draft {
    /// Rebuilds a stored draft; only stores call it.
    pub fn restore(d: DraftData) -> Draft {
        Draft(d)
    }

    pub fn data(&self) -> &DraftData {
        &self.0
    }

    /// Writes a draft in a mailbox that allows drafts.
    pub fn new(
        id: Uuid,
        m: &Mailbox,
        actor: &Actor,
        c: Content,
        reply: &Reply,
        now: Time,
    ) -> Result<Draft> {
        m.may_draft()?;
        let m = m.data();
        let domain = m.settings.address.split_once('@');
        let domain = domain.map_or("", |(_, domain)| domain);
        let mut d = DraftData {
            id,
            mailbox_id: m.id,
            account_id: m.account_id,
            version: 1,
            state: DraftState::Draft,
            content: c.clean()?,
            in_reply_to: String::new(),
            references: Vec::new(),
            message_id: format!("<{id}@{domain}>"),
            connection: actor.connection,
            decided_at: None,
            decision_note: String::new(),
            attachments: Vec::new(),
            copy: DraftCopy::default(),
            copy_error: String::new(),
            attempts: 0,
            last_error: String::new(),
            sending_since: None,
            sent_at: None,
            created_at: now,
            updated_at: now,
        };
        if !reply.message_id.is_empty() {
            let wrapped = |id: &String| format!("<{}>", id.trim_matches(['<', '>']));
            let all = reply.references.iter().chain([&reply.message_id]);
            d.references = all.map(wrapped).collect();
            d.in_reply_to = d.references.last().cloned().unwrap_or_default();
        }
        Ok(Draft(d))
    }

    pub(super) fn no_longer(&self) -> Error {
        self.wrong_state(|state| format!("the draft is {state} and can no longer be changed"))
    }

    fn wrong_state(&self, words: impl Fn(DraftState) -> String) -> Error {
        refusal(Kind::Precondition, words(self.0.state))
    }

    /// After a change the owner has to approve it once more.
    pub(super) fn changed(&mut self, now: Time) {
        (self.0.state, self.0.updated_at) = (DraftState::Draft, now);
        self.0.decided_at = None;
        self.0.decision_note.clear();
    }

    /// Replaces the content. A waiting, rejected or failed draft becomes a
    /// draft again: the owner has to approve the new content.
    pub fn edit(&mut self, m: &Mailbox, c: Content, now: Time) -> Result<()> {
        m.may_draft()?;
        if matches!(self.0.state, DraftState::Sending | DraftState::Sent) {
            return Err(self.no_longer());
        }
        self.0.content = c.clean()?;
        self.changed(now);
        Ok(())
    }

    /// Asks for the draft to be sent. The mailbox decides whether the owner
    /// must approve it first.
    pub fn request_send(&mut self, m: &Mailbox, sent_today: i64, now: Time) -> Result<Decision> {
        if self.0.state != DraftState::Draft {
            return Err(
                self.wrong_state(|state| format!("only a draft can be sent; this one is {state}"))
            );
        }
        let recipients = self.0.content.recipients();
        if recipients.is_empty() {
            return Err(refusal(Kind::Invalid, "the draft has no recipient"));
        }
        let c = &self.0.content;
        if c.subject.trim().is_empty() && c.text.trim().is_empty() {
            return Err(refusal(
                Kind::Invalid,
                "the draft has neither subject nor text",
            ));
        }
        let decision = m.send_decision(&recipients, sent_today)?;
        self.0.updated_at = now;
        match decision {
            Decision::SendNow => {
                self.0.state = DraftState::Approved;
                self.0.decided_at = Some(now);
                self.0.decision_note = m.data().settings.level.to_string();
            }
            Decision::NeedsApproval => self.0.state = DraftState::Waiting,
        }
        Ok(decision)
    }

    /// Lets a waiting draft go. Only the owner calls it, with the version they
    /// saw.
    pub fn approve(&mut self, now: Time) -> Result<()> {
        self.decide("approved")?;
        self.decided(DraftState::Approved, String::new(), now);
        Ok(())
    }

    /// Stops a waiting draft; the note tells the agent why.
    pub fn reject(&mut self, note: &str, now: Time) -> Result<()> {
        self.decide("rejected")?;
        let note = note.trim();
        if note.chars().count() > MAX_NOTE {
            return Err(refusal(
                Kind::Invalid,
                format!("the note may have at most {MAX_NOTE} characters"),
            ));
        }
        self.decided(DraftState::Rejected, note.to_owned(), now);
        Ok(())
    }

    fn decide(&self, what: &str) -> Result<()> {
        if self.0.state != DraftState::Waiting {
            return Err(self.wrong_state(|state| {
                format!("only a waiting draft can be {what}; this one is {state}")
            }));
        }
        Ok(())
    }

    fn decided(&mut self, state: DraftState, note: String, now: Time) {
        (self.0.state, self.0.decision_note) = (state, note);
        (self.0.decided_at, self.0.updated_at) = (Some(now), now);
    }

    /// Claims the draft for one send; the claim is saved before the network is
    /// touched. A failed or stalled send is started again only by the owner.
    pub fn start_sending(&mut self, by_owner: bool, now: Time) -> Result<()> {
        let again = by_owner && (self.0.state == DraftState::Failed || self.stalled(now));
        if self.0.state != DraftState::Approved && !again {
            return Err(
                self.wrong_state(|state| format!("the draft is {state} and cannot be sent now"))
            );
        }
        self.0.state = DraftState::Sending;
        (self.0.sending_since, self.0.updated_at) = (Some(now), now);
        self.0.last_error.clear();
        self.0.attempts += 1;
        Ok(())
    }

    fn being_sent(&self) -> Result<()> {
        if self.0.state != DraftState::Sending {
            return Err(
                self.wrong_state(|state| format!("the draft is not being sent; it is {state}"))
            );
        }
        Ok(())
    }

    /// Ends a send the server accepted.
    pub fn mark_sent(&mut self, now: Time) -> Result<()> {
        self.being_sent()?;
        self.0.state = DraftState::Sent;
        (self.0.sent_at, self.0.updated_at) = (Some(now), now);
        Ok(())
    }

    /// Ends a send that did not go through.
    pub fn mark_failed(&mut self, reason: &str, now: Time) -> Result<()> {
        self.being_sent()?;
        self.0.last_error = reason.chars().take(MAX_DRAFT_ERROR).collect();
        (self.0.state, self.0.updated_at) = (DraftState::Failed, now);
        Ok(())
    }

    /// Notes where the copy in the Drafts folder is, or why there is none.
    pub fn copied(&mut self, copy: &Result<DraftCopy>) {
        (self.0.copy, self.0.copy_error) = match copy {
            Ok(copy) => (*copy, String::new()),
            Err(e) => (DraftCopy::default(), e.to_string()),
        };
    }

    /// Refuses to delete a draft that is on its way, or whose recipients still
    /// have a link to one of its files (`shared`): it would go with the draft.
    pub fn check_delete(&self, shared: &[SharedFile], now: Time) -> Result<()> {
        if self.0.state == DraftState::Sent
            && let Some(f) = shared.iter().find(|f| f.available(now))
        {
            return Err(refusal(
                Kind::Precondition,
                format!(
                    "the mail has a link to {:?}, which works until {}; the owner can stop sharing the file in the Outbox, then this can be deleted",
                    f.data().info.name,
                    super::day(f.data().last_day())
                ),
            ));
        }
        if self.0.state == DraftState::Sending && !self.stalled(now) {
            return Err(refusal(
                Kind::Precondition,
                "the draft is being sent; wait for the result",
            ));
        }
        Ok(())
    }

    /// Whether a send never finished.
    pub fn stalled(&self, now: Time) -> bool {
        let since = self.0.sending_since;
        self.0.state == DraftState::Sending && since.is_none_or(|since| now - since > STALL_AFTER)
    }

    /// Builds the message as it is sent and filed: plain text in UTF-8, with
    /// the files as multipart/mixed. `files` are the bytes of the draft's
    /// attachments; a missing one is an error, not a silent gap. `links` are
    /// the files the mail does not carry. Bcc is not written; the server gets
    /// those addresses as recipients only. `random` keeps the parts apart.
    pub fn compose(
        &self,
        m: &Mailbox,
        date: Time,
        files: &[(Uuid, Vec<u8>)],
        links: &[Link],
        random: &str,
    ) -> Result<Vec<u8>> {
        let d = &self.0;
        let (text, html) = with_links(&d.content, links);
        let behind = d.attachments.iter().filter(|a| a.link).count();
        if links.len() != behind {
            return Err(fault(format!(
                "draft {} has {behind} files behind links, {} given",
                d.id,
                links.len()
            )));
        }
        let format = time::format_description::well_known::Rfc2822;
        let mut head = String::new();
        let mut header = |name: &str, value: &str| {
            if !value.is_empty() {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
        };
        header("From", &m.data().settings.address);
        header("To", &d.content.to.join(", "));
        header("Cc", &d.content.cc.join(", "));
        header("Subject", &mime::encoded_words(&d.content.subject));
        header("Date", &date.format(&format)?);
        header("Message-ID", &d.message_id);
        header("In-Reply-To", &d.in_reply_to);
        header("References", &d.references.join(" "));
        header("MIME-Version", "1.0");
        header("User-Agent", "mailgate");

        const QP: (&str, &str) = ("Content-Transfer-Encoding", "quoted-printable");
        // The text, or text and HTML as alternatives, with the content type
        // that names it.
        let plain = ("text/plain; charset=utf-8", mime::quoted_printable(&text));
        let (mut kind, mut body, mut encoding) =
            (plain.0.to_owned(), plain.1.into_bytes(), Some(QP));
        if !html.is_empty() {
            let mut parts = mime::Parts::new(format!("a{random}"));
            let html = mime::quoted_printable(&html).into_bytes();
            for (kind, body) in [(plain.0, &body), ("text/html; charset=utf-8", &html)] {
                parts.add(&[QP, ("Content-Type", kind)], body);
            }
            (kind, body) = parts.end("alternative");
            encoding = None;
        }
        if d.attachments.len() > behind {
            let mut parts = mime::Parts::new(format!("m{random}"));
            let mut headers = vec![("Content-Type", kind.as_str())];
            headers.extend(encoding.take());
            parts.add(&headers, &body);
            for a in d.attachments.iter().filter(|a| !a.link) {
                let Some((_, data)) = files.iter().find(|(id, _)| *id == a.id) else {
                    return Err(fault(format!(
                        "attachment {} of draft {} has no data",
                        a.id, d.id
                    )));
                };
                // The type may bring parameters of its own ("text/plain;
                // charset=utf-8").
                let (kind, mut params) = mime::parse_media_type(&a.content_type)
                    .unwrap_or_else(|| ("application/octet-stream".into(), Vec::new()));
                params.retain(|(key, _)| key != "name");
                params.push(("name".into(), mime::encoded_words(&a.name)));
                let params: Vec<(&str, &str)> = params
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                let kind = mime::format_media_type(&kind, &params);
                let place = mime::format_media_type("attachment", &[("filename", &a.name)]);
                let headers = [
                    ("Content-Disposition", place.as_str()),
                    ("Content-Transfer-Encoding", "base64"),
                    ("Content-Type", &kind),
                ];
                parts.add(&headers, mime::base64_lines(data).as_bytes());
            }
            (kind, body) = parts.end("mixed");
        }
        head.push_str(&format!("Content-Type: {kind}\r\n"));
        if let Some((name, value)) = encoding {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        let mut message = head.into_bytes();
        message.append(&mut body);
        Ok(message)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::mailbox::tests::{NOW, mailbox, settings};
    use super::super::shared::tests::LIMITS;
    use super::super::{AttachmentFile, Level};
    use super::*;

    fn box_with(level: Level) -> Mailbox {
        let mut s = settings();
        (s.level, s.allowlist) = (level, vec!["@friends.test".into()]);
        mailbox(s).unwrap()
    }

    fn agent() -> Actor {
        Actor {
            connection: Some(Uuid::from_u128(9)),
            ..Default::default()
        }
    }

    fn content(to: &[&str], subject: &str, text: &str) -> Content {
        Content {
            to: to.iter().map(|s| s.to_string()).collect(),
            subject: subject.into(),
            text: text.into(),
            ..Default::default()
        }
    }

    fn new(m: &Mailbox, c: Content, reply: &Reply) -> Result<Draft> {
        Draft::new(Uuid::from_u128(5), m, &agent(), c, reply, NOW)
    }

    pub fn draft_in(m: &Mailbox, state: DraftState) -> Draft {
        let c = content(&["anna@friends.test"], "Hi", "Hello");
        let mut d = new(m, c, &Reply::default()).unwrap();
        d.0.state = state;
        d.0.sending_since = (state == DraftState::Sending).then_some(NOW);
        d
    }

    #[test]
    fn a_new_draft() {
        let m = box_with(Level::Approve);
        let to = ["Anna <ANNA@friends.test>", "anna@friends.test"];
        let reply = Reply {
            message_id: "1@bank.test".into(),
            references: vec!["<0@bank.test>".into()],
        };
        let d = new(&m, content(&to, " Re:   x ", "t"), &reply).unwrap();
        let d = d.data();
        assert_eq!(d.content.to, ["anna@friends.test"]);
        assert_eq!(
            (d.content.subject.as_str(), d.state),
            ("Re: x", DraftState::Draft)
        );
        assert_eq!(d.connection, agent().connection);
        assert_eq!(d.in_reply_to, "<1@bank.test>");
        assert_eq!(d.references, ["<0@bank.test>", "<1@bank.test>"]);
        assert!(d.message_id.ends_with("@example.com>"));

        let none = Reply::default();
        let e = new(&box_with(Level::Read), Content::default(), &none).unwrap_err();
        assert!(e.is(Kind::Forbidden), "read-only mailbox: {e}");
        let e = new(&m, content(&["nope"], "", ""), &none).unwrap_err();
        assert!(e.is(Kind::Invalid), "bad recipient: {e}");
        let html = Content {
            html: "<p>Hi</p>".into(),
            ..Default::default()
        };
        let e = new(&m, html, &none).unwrap_err();
        assert!(e.is(Kind::Invalid), "HTML without text: {e}");
    }

    /// Every action in every state: what is allowed and where it leads.
    #[test]
    fn transitions() {
        use DraftState::*;
        const LATER: Time = NOW.saturating_add(Duration::MINUTE);
        type Act = fn(&mut super::Draft, &Mailbox) -> Result<()>;
        type Allowed = &'static [(DraftState, DraftState)];
        let actions: [(&str, Act, Allowed); 8] = [
            (
                "edit",
                |d, m| d.edit(m, content(&["b@x.test"], "", "new"), LATER),
                &[
                    (Draft, Draft),
                    (Waiting, Draft),
                    (Approved, Draft),
                    (Rejected, Draft),
                    (Failed, Draft),
                ],
            ),
            (
                "request",
                |d, m| d.request_send(m, 0, LATER).map(|_| ()),
                &[(Draft, Waiting)],
            ),
            ("approve", |d, _| d.approve(LATER), &[(Waiting, Approved)]),
            (
                "reject",
                |d, _| d.reject("no", LATER),
                &[(Waiting, Rejected)],
            ),
            (
                "send by agent",
                |d, _| d.start_sending(false, LATER),
                &[(Approved, Sending)],
            ),
            (
                "send by owner",
                |d, _| d.start_sending(true, LATER),
                &[(Approved, Sending), (Failed, Sending)],
            ),
            ("sent", |d, _| d.mark_sent(LATER), &[(Sending, Sent)]),
            (
                "failed",
                |d, _| d.mark_failed("x", LATER),
                &[(Sending, Failed)],
            ),
        ];
        let m = box_with(Level::Approve);
        for (name, act, allowed) in actions {
            for state in DraftState::ALL {
                let mut d = draft_in(&m, *state);
                let done = act(&mut d, &m);
                match allowed.iter().find(|(from, _)| from == state) {
                    Some((_, to)) => {
                        assert!(done.is_ok(), "{name} in {state}: {done:?}");
                        assert_eq!(d.0.state, *to, "{name} in {state}");
                    }
                    None => assert!(
                        done.is_err_and(|e| e.is(Kind::Precondition)),
                        "{name} in {state} must be refused"
                    ),
                }
            }
        }
    }

    #[test]
    fn a_stalled_send() {
        let mut d = draft_in(&box_with(Level::Approve), DraftState::Sending);
        assert!(!d.stalled(NOW + STALL_AFTER));
        assert!(d.stalled(NOW + STALL_AFTER + Duration::SECOND));
        let later = NOW + Duration::HOUR;
        // An agent never resends it, and nobody deletes one that is being sent.
        assert!(
            d.start_sending(false, later)
                .unwrap_err()
                .is(Kind::Precondition)
        );
        assert!(d.check_delete(&[], NOW).unwrap_err().is(Kind::Precondition));
        d.start_sending(true, later).unwrap();
        assert_eq!(d.0.attempts, 1);
    }

    #[test]
    fn request_by_level() {
        let request = |m: &Mailbox, sent_today| {
            let mut d = draft_in(m, DraftState::Draft);
            d.request_send(m, sent_today, NOW).map(|_| d.0.state)
        };
        let ask = |level| request(&box_with(level), 0);
        assert_eq!(ask(Level::Approve).unwrap(), DraftState::Waiting);
        assert_eq!(ask(Level::Allowlist).unwrap(), DraftState::Approved);
        assert!(ask(Level::Drafts).unwrap_err().is(Kind::Forbidden));
        // Direct: everything goes, until the daily limit.
        let mut s = settings();
        (s.level, s.daily_limit) = (Level::Direct, 2);
        let m = mailbox(s).unwrap();
        assert_eq!(request(&m, 1).unwrap(), DraftState::Approved);
        assert_eq!(request(&m, 2).unwrap(), DraftState::Waiting);

        let m = box_with(Level::Approve);
        let mut d = new(&m, content(&[], "", "x"), &Reply::default()).unwrap();
        let e = d.request_send(&m, 0, NOW).unwrap_err();
        assert!(e.is(Kind::Invalid), "no recipient: {e}");
    }

    fn composed(d: &Draft, m: &Mailbox, files: &[(Uuid, Vec<u8>)]) -> String {
        String::from_utf8(d.compose(m, NOW, files, &[], "R").unwrap()).unwrap()
    }

    #[track_caller]
    fn has(message: &str, wanted: &[&str]) {
        for want in wanted {
            assert!(message.contains(want), "missing {want:?} in\n{message}");
        }
    }

    #[test]
    fn a_message() {
        let m = box_with(Level::Approve);
        let c = Content {
            bcc: vec!["secret@x.test".into()],
            ..content(&["anna@friends.test"], "Grüße", "Hallo Anna,\nbis bald.")
        };
        let reply = Reply {
            message_id: "<1@a.test>".into(),
            references: vec![],
        };
        let message = composed(&new(&m, c, &reply).unwrap(), &m, &[]);
        let wanted = [
            "From: jean@example.com\r\n",
            "To: anna@friends.test\r\n",
            "Subject: =?utf-8?q?Gr=C3=BC=C3=9Fe?=\r\n",
            "Date: Tue, 15 Dec 2026 12:00:00 +0000\r\n",
            "In-Reply-To: <1@a.test>\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "\r\n\r\nHallo Anna,\r\nbis bald.",
        ];
        has(&message, &wanted);
        assert!(!message.contains("secret@x.test"), "Bcc must not appear");
    }

    #[test]
    fn a_message_with_html() {
        let m = box_with(Level::Approve);
        let c = Content {
            html: "<p>Hi <b>there</b></p>".into(),
            ..content(&["a@b.test"], "", "Hi")
        };
        let message = composed(&new(&m, c, &Reply::default()).unwrap(), &m, &[]);
        has(
            &message,
            &["multipart/alternative; boundary=", "<b>there</b>"],
        );
        // The plain part comes first, HTML last (RFC 2046: last is preferred).
        let plain = message.find("text/plain; charset=utf-8").unwrap();
        assert!(plain < message.find("text/html; charset=utf-8").unwrap());
    }

    #[test]
    fn attachments() {
        let m = box_with(Level::Approve);
        let mut d = draft_in(&m, DraftState::Waiting);
        let bytes = b"%PDF-1.7 data".to_vec();
        let id = Uuid::from_u128(3);
        let f = AttachmentFile::new(id, "Rechnung Dez.pdf", "", bytes, LIMITS.file).unwrap();
        d.attach(&m, f.info.clone(), &LIMITS, NOW).unwrap();
        assert_eq!(d.0.state, DraftState::Draft, "attaching takes it back");
        let big = AttachmentInfo {
            size: LIMITS.draft(),
            ..Default::default()
        };
        let e = d.attach(&m, big, &LIMITS, NOW).unwrap_err();
        assert!(e.is(Kind::Invalid), "total over the limit: {e}");

        let message = composed(&d, &m, &[(id, f.data)]);
        has(
            &message,
            &[
                "Content-Type: multipart/mixed; boundary=\"mR\"\r\n",
                "Content-Disposition: attachment; filename=\"Rechnung Dez.pdf\"\r\n",
                "Content-Type: application/pdf; name=\"Rechnung Dez.pdf\"\r\n",
                "\r\n\r\nJVBERi0xLjcgZGF0YQ==\r\n\r\n--mR--\r\n",
            ],
        );
        // A missing file is an error, not a silent gap.
        assert!(d.compose(&m, NOW, &[], &[], "R").is_err());
        d.detach(&m, id, NOW).unwrap();
        assert!(d.0.attachments.is_empty());
        let e = draft_in(&m, DraftState::Sent).attach(&m, f.info, &LIMITS, NOW);
        assert!(e.unwrap_err().is(Kind::Precondition));
    }
}
