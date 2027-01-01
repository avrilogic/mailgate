//! Reads mailboxes: folders, search, messages. It opens one connection per
//! call, logs in with the app password and logs out again. Messages are
//! fetched part by part, so attachments are never downloaded without need.

mod parts;
mod session;
mod text;
mod value;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use mailgate_core::kernel::{Error, Kind, Result, Time, async_trait, refusal};
use mailgate_core::mail::{
    AttachmentFile, AttachmentInfo, DraftCopy, Folder, Folders, Imap, Login, Message, Query,
    Security, Summary,
};
use rustls::ClientConfig;
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;

use self::parts::{Content, Envelope, Part, arrival, parts};
use self::session::{Answer, Command, Failed, Session};
use self::value::{Row, Value, from_utf7};
use super::wire::{self, Wire};
use crate::netguard::Guard;

/// How long the server may say nothing.
const SILENCE: Duration = Duration::from_secs(30);
const MAX_FOLDERS: usize = 200;
const SNIPPET_BYTES: usize = 1024;
const MAX_SNIPPETS: usize = 25;
/// The most of one text part that is fetched.
const MAX_TEXT: usize = 1 << 20;

pub struct Client {
    pub guard: Guard,
    pub tls: Arc<ClientConfig>,
}

impl Client {
    async fn open(&self, l: &Login) -> Result<Session> {
        let server = &l.imap;
        let host = &server.host;
        let wire = Wire::open(&self.guard, &self.tls, "IMAP", server, SILENCE).await?;
        let mut s = Session::new(wire);
        if server.security == Security::Tls {
            s.greeting().await.map_err(|e| {
                let msg = format!("the IMAP server {host} did not greet: {}", e.words());
                refusal(Kind::Precondition, msg)
            })?;
        } else {
            let no_tls = |e: Failed| wire::failed("STARTTLS", "IMAP", server, &e.words());
            s.greeting().await.map_err(no_tls)?;
            s.run(Command::new("STARTTLS")).await.map_err(no_tls)?;
            let secured = s.into_wire().secure(&self.tls, host).await;
            s = Session::new(secured.map_err(|e| no_tls(e.into()))?);
        }
        s.login(&l.username, &l.password).await.map_err(|e| {
            // A server that repeats the command must not show the password.
            let bare = |text: &str| text.replace('\\', "");
            let shown = |text: &str| bare(text).contains(&bare(&l.password));
            let why = match e {
                Failed::Refused(text) if text.is_empty() || shown(&text) => {
                    "no reason given".into()
                }
                Failed::Refused(text) => text,
                Failed::Broken(_) => "connection lost".into(),
            };
            let user = &l.username;
            refusal(
                Kind::Precondition,
                format!("the IMAP server refused the login for {user} ({why}); check the user name and the app password"),
            )
        })?;
        Ok(s)
    }
}

/// Runs one piece of work on a connection of its own. Only a connection that
/// still works gets a goodbye.
macro_rules! session {
    ($client:expr, $login:expr, |$s:ident| $work:expr) => {{
        let mut $s = $client.open($login).await?;
        let done = $work.await;
        if !matches!(done, Err(Error::Fault(_))) {
            $s.logout().await;
        }
        done
    }};
}

#[async_trait]
impl Imap for Client {
    async fn check(&self, l: &Login) -> Result<Folders> {
        session!(self, l, |s| s.special_folders())
    }

    async fn folders(&self, l: &Login) -> Result<Vec<Folder>> {
        session!(self, l, |s| s.folders())
    }

    async fn search(&self, l: &Login, q: &Query) -> Result<Vec<Summary>> {
        session!(self, l, |s| s.search(q))
    }

    async fn message(
        &self,
        l: &Login,
        folder: &str,
        uid: u32,
        max_chars: usize,
    ) -> Result<Message> {
        session!(self, l, |s| s.message(folder, uid, max_chars))
    }

    async fn attachment(
        &self,
        l: &Login,
        folder: &str,
        uid: u32,
        id: &str,
        max: i64,
    ) -> Result<AttachmentFile> {
        session!(self, l, |s| s.attachment(folder, uid, id, max))
    }

    async fn move_to(&self, l: &Login, folder: &str, uid: u32, to: &str) -> Result<()> {
        session!(self, l, |s| s.move_to(folder, uid, to))
    }

    async fn mark(
        &self,
        l: &Login,
        folder: &str,
        uid: u32,
        set: &[String],
        clear: &[String],
    ) -> Result<()> {
        session!(self, l, |s| s.mark(folder, uid, set, clear))
    }

    async fn append(&self, l: &Login, folder: &str, msg: &[u8], draft: bool) -> Result<DraftCopy> {
        session!(self, l, |s| s.append(folder, msg, draft))
    }

    async fn remove(&self, l: &Login, folder: &str, c: DraftCopy) -> Result<()> {
        if c.uid == 0 {
            return Ok(());
        }
        session!(self, l, |s| s.remove(folder, c))
    }
}

/// A folder as the server lists it.
struct Listed {
    name: String,
    special: &'static str,
}

const SPECIAL: &[(&str, &str)] = &[
    ("\\Drafts", "drafts"),
    ("\\Sent", "sent"),
    ("\\Trash", "trash"),
    ("\\Junk", "junk"),
    ("\\Archive", "archive"),
];
/// Usual names where a server does not say what a folder is for.
const USUAL_DRAFTS: &[&str] = &[
    "drafts",
    "entwürfe",
    "inbox.drafts",
    "[gmail]/drafts",
    "brouillons",
];
const USUAL_SENT: &[&str] = &[
    "sent",
    "sent items",
    "sent messages",
    "gesendet",
    "gesendete objekte",
    "gesendete elemente",
    "inbox.sent",
    "[gmail]/sent mail",
];

/// What a server tells about one message, by the name of the item.
#[derive(Default)]
struct Fetched(HashMap<String, Value>);

impl Fetched {
    fn get(&self, item: &str) -> &Value {
        self.0.get(item).unwrap_or(&Value::Nil)
    }

    /// The bytes of the only section that was asked for.
    fn section(&self) -> Option<&[u8]> {
        let section = self.0.iter().find(|(item, _)| item.starts_with("BODY["));
        section.map(|(_, value)| value.bytes())
    }

    fn into_section(self) -> Option<Vec<u8>> {
        let mut items = self.0.into_iter();
        let (_, value) = items.find(|(item, _)| item.starts_with("BODY["))?;
        Some(value.into_bytes())
    }

    /// The date the sender gave, otherwise when the message came.
    fn date(&self, e: &Envelope) -> Option<Time> {
        e.date.or_else(|| arrival(&self.get("INTERNALDATE").text()))
    }
}

/// Reads what the server said of messages. It may tell of one in pieces, and
/// of some nobody asked for.
fn fetched(rows: Vec<Row>) -> HashMap<u32, Fetched> {
    let mut messages: HashMap<u32, Fetched> = HashMap::new();
    for mut row in rows {
        let fetched = row.get(1).is_some_and(|word| word.is("FETCH"));
        let Some(Value::List(list)) = row.pop().filter(|_| fetched) else {
            continue;
        };
        let (mut items, mut list) = (HashMap::new(), list.into_iter());
        while let (Some(name), Some(value)) = (list.next(), list.next()) {
            items.insert(name.text().to_uppercase(), value);
        }
        if let Some(uid) = items.get("UID").map(Value::number) {
            messages.entry(uid).or_default().0.extend(items);
        }
    }
    messages
}

fn no_folder(name: &str) -> Error {
    refusal(
        Kind::NotFound,
        format!("there is no folder {name:?}; list_folders shows the names"),
    )
}

fn no_message(uid: u32, folder: &str) -> Error {
    refusal(
        Kind::NotFound,
        format!("there is no message with uid {uid} in {folder:?}"),
    )
}

/// The work of one call each.
impl Session {
    async fn list(&mut self) -> Result<Vec<Listed>> {
        let mut list = Command::new(r#"LIST "" "*""#);
        if self.can("SPECIAL-USE") {
            list = list.word("RETURN (SPECIAL-USE)");
        }
        let rows = self.run(list).await;
        let rows = rows.map_err(|e| e.during("listing folders failed"))?;
        let listed = rows.iter().filter_map(|row| {
            let [word, flags, _, name, ..] = &row[..] else {
                return None;
            };
            let has = |flag: &str| flags.list().iter().any(|f| f.is(flag));
            if !word.is("LIST") || has("\\NoSelect") || has("\\NonExistent") {
                return None;
            }
            let special = SPECIAL.iter().find(|(flag, _)| has(flag));
            let (name, special) = match name.is("INBOX") {
                true => ("INBOX".into(), "inbox"),
                false => (from_utf7(name.bytes()), special.map_or("", |(_, s)| s)),
            };
            Some(Listed { name, special })
        });
        Ok(listed.take(MAX_FOLDERS).collect())
    }

    async fn special_folders(&mut self) -> Result<Folders> {
        let list = self.list().await?;
        let find = |special: &str, usual: &[&str]| {
            let marked = list.iter().rfind(|f| f.special == special);
            let named = || {
                let mut folders = list.iter();
                folders.find(|f| usual.contains(&f.name.to_lowercase().as_str()))
            };
            let found = marked.or_else(named);
            found.map(|f| f.name.clone()).unwrap_or_default()
        };
        Ok(Folders {
            drafts: find("drafts", USUAL_DRAFTS),
            sent: find("sent", USUAL_SENT),
        })
    }

    async fn folders(&mut self) -> Result<Vec<Folder>> {
        let mut folders = Vec::new();
        for Listed { name, special } in self.list().await? {
            let counts = match self.status(&name).await {
                Ok(counts) => counts,
                Err(Failed::Refused(_)) => (0, 0),
                Err(e) => return Err(e.during("counting messages failed")),
            };
            folders.push(Folder {
                name,
                special: special.into(),
                messages: counts.0,
                unseen: counts.1,
            });
        }
        Ok(folders)
    }

    /// The number of messages in a folder, and of those not seen.
    async fn status(&mut self, folder: &str) -> std::result::Result<(u32, u32), Failed> {
        let status = Command::new("STATUS").folder(folder);
        let rows = self.run(status.word("(MESSAGES UNSEEN)")).await?;
        let row = rows.iter().find(|row| row[0].is("STATUS"));
        let counts = row.and_then(|row| row.last()).map_or(&[][..], Value::list);
        let count = |what| {
            let found = counts.as_chunks().0.iter().find(|[name, _]| name.is(what));
            found.map_or(0, |[_, n]| n.number())
        };
        Ok((count("MESSAGES"), count("UNSEEN")))
    }

    /// Opens a folder, by EXAMINE only for reading.
    async fn select(&mut self, how: &str, folder: &str) -> Result<()> {
        let opened = self.run(Command::new(how).folder(folder)).await;
        opened.map(drop).map_err(|e| match e {
            Failed::Refused(_) => no_folder(folder),
            e => e.during("opening the folder failed"),
        })
    }

    /// Asks for items of messages in the open folder.
    async fn fetch(
        &mut self,
        uids: &[u32],
        items: &str,
    ) -> std::result::Result<HashMap<u32, Fetched>, Failed> {
        let uids: Vec<String> = uids.iter().map(u32::to_string).collect();
        let command = format!("UID FETCH {} (UID {items})", uids.join(","));
        self.run(Command::new(command)).await.map(fetched)
    }

    async fn search(&mut self, q: &Query) -> Result<Vec<Summary>> {
        self.select("EXAMINE", &q.folder).await?;
        let found = self.run(criteria(q)).await;
        let found = found.map_err(|e| e.during("search failed"))?;
        let found = found.iter().filter(|row| row[0].is("SEARCH"));
        let mut uids: Vec<u32> = found.flat_map(|row| &row[1..]).map(Value::number).collect();
        uids.retain(|uid| *uid > 0);
        uids.sort_unstable_by(|a, b| b.cmp(a));
        uids.dedup();
        uids.truncate(usize::try_from(q.limit).unwrap_or(0));
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let items = "ENVELOPE FLAGS INTERNALDATE BODYSTRUCTURE";
        let fetched = self.fetch(&uids, items).await;
        let fetched = fetched.map_err(|e| e.during("fetching messages failed"))?;
        let mut summaries = Vec::new();
        for (at, uid) in uids.into_iter().enumerate() {
            let Some(m) = fetched.get(&uid) else {
                continue;
            };
            let e = Envelope::read(m.get("ENVELOPE"));
            let content = Content::read(m.get("BODYSTRUCTURE"));
            let flags = m.get("FLAGS").list().iter();
            let flags = flags.map(|f| f.text().to_lowercase().trim_start_matches('\\').to_owned());
            let text = content.text.filter(|_| at < MAX_SNIPPETS);
            summaries.push(Summary {
                uid,
                date: m.date(&e),
                from: e.from,
                to: e.to,
                subject: e.subject,
                snippet: match text {
                    Some(part) => self.snippet(uid, &part).await?,
                    None => String::new(),
                },
                flags: flags.collect(),
                has_attachments: !content.attachments.is_empty(),
            });
        }
        Ok(summaries)
    }

    /// The beginning of a text; empty if the server refuses it.
    async fn snippet(&mut self, uid: u32, part: &Part) -> Result<String> {
        match self.text(uid, part, SNIPPET_BYTES).await {
            Ok((text, _)) => Ok(text::snippet(&text)),
            Err(Failed::Refused(_)) => Ok(String::new()),
            Err(e) => Err(e.during("fetching the text failed")),
        }
    }

    /// Fetches a text part as plain text, and tells whether it was cut.
    async fn text(
        &mut self,
        uid: u32,
        part: &Part,
        limit: usize,
    ) -> std::result::Result<(String, bool), Failed> {
        let item = format!("BODY.PEEK[{}]<0.{limit}>", part.id);
        let fetched = self.fetch(&[uid], &item).await?;
        let Some(raw) = fetched.get(&uid).and_then(Fetched::section) else {
            return Ok((String::new(), false));
        };
        let mut text = text::decode(raw.to_vec(), &part.encoding, &part.charset);
        if part.media == "text/html" {
            text = text::from_html(&text);
        }
        Ok((text, part.size as usize > limit))
    }

    async fn message(&mut self, folder: &str, uid: u32, max_chars: usize) -> Result<Message> {
        self.select("EXAMINE", folder).await?;
        let items = "ENVELOPE INTERNALDATE BODYSTRUCTURE BODY.PEEK[HEADER.FIELDS (References)]";
        let mut fetched = self
            .fetch(&[uid], items)
            .await
            .map_err(|e| e.during("fetching the message failed"))?;
        let m = fetched
            .remove(&uid)
            .ok_or_else(|| no_message(uid, folder))?;
        let e = Envelope::read(m.get("ENVELOPE"));
        let references = text::utf8(m.section().unwrap_or_default());
        let references = references.split_once(':').map_or("", |(_, ids)| ids);
        let content = Content::read(m.get("BODYSTRUCTURE"));
        let (mut text, mut truncated) = (String::new(), false);
        if let Some(part) = content.text {
            let limit = max_chars.saturating_mul(4).min(MAX_TEXT);
            let fetched = self.text(uid, &part, limit).await;
            (text, truncated) = fetched.map_err(|e| e.during("fetching the text failed"))?;
            if let Some((end, _)) = text.char_indices().nth(max_chars) {
                text.truncate(end);
                truncated = true;
            }
        }
        Ok(Message {
            uid,
            folder: folder.to_owned(),
            date: m.date(&e),
            from: e.from,
            to: e.to,
            cc: e.cc,
            reply_to: e.reply_to,
            subject: e.subject,
            message_id: e.message_id,
            in_reply_to: e.in_reply_to,
            references: references.split_whitespace().map(str::to_owned).collect(),
            text: text.trim().to_owned(),
            truncated,
            attachments: content.attachments,
        })
    }

    async fn attachment(
        &mut self,
        folder: &str,
        uid: u32,
        id: &str,
        max: i64,
    ) -> Result<AttachmentFile> {
        self.select("EXAMINE", folder).await?;
        let fetched = self.fetch(&[uid], "BODYSTRUCTURE").await;
        let fetched = fetched.map_err(|e| e.during("fetching the message failed"))?;
        let m = fetched.get(&uid).ok_or_else(|| no_message(uid, folder))?;
        let mut all = parts(m.get("BODYSTRUCTURE")).into_iter();
        let part = all.find(|p| p.id == id).ok_or_else(|| {
            refusal(
                Kind::NotFound,
                format!("the message has no attachment {id:?}; get_message lists them"),
            )
        })?;
        // The encoded size is about 4/3 of the file for base64.
        if i64::from(part.size) * 3 / 4 > max {
            return Err(refusal(
                Kind::Invalid,
                format!("the attachment is larger than {} MB", max >> 20),
            ));
        }
        let fetched = self.fetch(&[uid], &format!("BODY.PEEK[{id}]")).await;
        let mut fetched = fetched.map_err(|e| e.during("fetching the attachment failed"))?;
        let raw = fetched.remove(&uid).and_then(Fetched::into_section);
        let raw = raw.ok_or_else(|| {
            let msg = format!("the attachment {id:?} is empty");
            refusal(Kind::NotFound, msg)
        })?;
        let (data, whole) = text::undo(raw, &part.encoding);
        if !whole {
            let msg = format!("the attachment {id:?} cannot be decoded");
            return Err(refusal(Kind::Precondition, msg));
        }
        let info = AttachmentInfo {
            name: match part.name.is_empty() {
                true => format!("attachment-{id}"),
                false => part.name,
            },
            content_type: part.media,
            size: data.len() as i64,
            ..AttachmentInfo::default()
        };
        Ok(AttachmentFile { info, data })
    }

    async fn move_to(&mut self, folder: &str, uid: u32, to: &str) -> Result<()> {
        self.select("SELECT", folder).await?;
        // Some servers would create the folder.
        self.status(to).await.map_err(|e| match e {
            Failed::Refused(_) => no_folder(to),
            e => e.during("opening the folder failed"),
        })?;
        let failed = |e: Failed| e.during("moving the message failed");
        if self.can("MOVE") {
            let command = Command::new(format!("UID MOVE {uid}")).folder(to);
            return self.run(command).await.map(drop).map_err(failed);
        }
        let copy = Command::new(format!("UID COPY {uid}")).folder(to);
        self.run(copy).await.map_err(failed)?;
        self.store(uid, '+', "\\Deleted").await.map_err(failed)?;
        self.expunge(uid).await.map_err(failed)
    }

    /// Removes a message marked deleted, if the server can do that for one. A
    /// plain EXPUNGE would also remove what the person marked.
    async fn expunge(&mut self, uid: u32) -> std::result::Result<(), Failed> {
        if self.can("UIDPLUS") || self.can("IMAP4rev2") {
            self.run(Command::new(format!("UID EXPUNGE {uid}"))).await?;
        }
        Ok(())
    }

    /// Sets (+) or clears (-) flags of a message.
    async fn store(&mut self, uid: u32, sign: char, flags: &str) -> Answer {
        let command = format!("UID STORE {uid} {sign}FLAGS.SILENT ({flags})");
        self.run(Command::new(command)).await
    }

    async fn mark(
        &mut self,
        folder: &str,
        uid: u32,
        set: &[String],
        clear: &[String],
    ) -> Result<()> {
        self.select("SELECT", folder).await?;
        for (sign, names) in [('+', set), ('-', clear)] {
            if !names.is_empty() {
                let flag = |n: &String| format!("\\{}{}", n[..1].to_uppercase(), &n[1..]);
                let flags: Vec<String> = names.iter().map(flag).collect();
                let stored = self.store(uid, sign, &flags.join(" ")).await;
                stored.map_err(|e| e.during("marking the message failed"))?;
            }
        }
        Ok(())
    }

    async fn append(&mut self, folder: &str, msg: &[u8], draft: bool) -> Result<DraftCopy> {
        const DATE: &[BorrowedFormatItem] = format_description!(
            version = 2,
            "[day padding:space]-[month repr:short]-[year] [hour]:[minute]:[second] +0000"
        );
        let now = Time::now_utc().format(DATE)?;
        let flags = if draft {
            "(\\Seen \\Draft)"
        } else {
            "(\\Seen)"
        };
        let command = Command::new("APPEND").folder(folder).word(flags);
        let filed = self.run(command.text(&now).literal(msg)).await;
        let rows = filed.map_err(|e| match e {
            Failed::Refused(_) => e.during(&format!("filing in {folder:?} failed")),
            e => e.during("filing the message failed"),
        })?;
        let copy = rows.iter().find_map(|row| match &row[..] {
            [word, validity, uid] if word.is("APPENDUID") => Some(DraftCopy {
                uid: uid.number(),
                validity: validity.number(),
            }),
            _ => None,
        });
        Ok(copy.unwrap_or_default())
    }

    async fn remove(&mut self, folder: &str, c: DraftCopy) -> Result<()> {
        let opened = self.run(Command::new("SELECT").folder(folder)).await;
        let rows = opened.map_err(|e| e.during("opening the folder failed"))?;
        let validity = rows.iter().find(|row| row[0].is("UIDVALIDITY"));
        let validity = validity.and_then(|row| row.get(1)).map_or(0, Value::number);
        if c.validity != 0 && validity != c.validity {
            return Ok(()); // the folder was made anew; the copy is gone
        }
        let marked = self.store(c.uid, '+', "\\Deleted").await;
        marked.map_err(|e| e.during("marking the copy deleted failed"))?;
        let removed = self.expunge(c.uid).await;
        removed.map_err(|e| e.during("removing the copy failed"))
    }
}

/// The command that finds messages.
fn criteria(q: &Query) -> Command<'static> {
    const DATE: &[BorrowedFormatItem] =
        format_description!(version = 2, "[day padding:none]-[month repr:short]-[year]");
    let fields = [
        ("FROM", &q.from),
        ("TO", &q.to),
        ("SUBJECT", &q.subject),
        ("TEXT", &q.text),
    ];
    let ascii = fields.iter().all(|(_, value)| value.is_ascii());
    let mut c = Command::new(match ascii {
        true => "UID SEARCH UNDELETED",
        false => "UID SEARCH CHARSET UTF-8 UNDELETED",
    });
    for (word, date) in [("SINCE", q.since), ("BEFORE", q.before)] {
        if let Some(date) = date.and_then(|d| d.format(DATE).ok()) {
            c = c.word(word).word(&date);
        }
    }
    if q.unread {
        c = c.word("UNSEEN");
    }
    for (word, value) in fields {
        let value = value.trim();
        if !value.is_empty() {
            c = c.word(word).text(value);
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;
    use crate::mail::wire::script;

    /// Does work on a connection to a server that answers these steps.
    macro_rules! on {
        ($steps:expr, |$s:ident| $work:expr) => {{
            let (wire, server) = script::play(&$steps);
            let mut $s = Session::new(wire);
            let done = $work.await;
            drop($s);
            (done, server.await.unwrap())
        }};
    }

    #[tokio::test]
    async fn search_sends_and_reads_literals() {
        let fetched = format!(
            "* 1 FETCH (UID 3 FLAGS (\\Seen) ENVELOPE (NIL {{300}}\r\n{} NIL NIL NIL NIL NIL NIL NIL NIL))\r\n\
             * 2 FETCH (FLAGS (\\Flagged))\r\n\
             * 2 FETCH (UID 9 INTERNALDATE \"14-Dec-2026 10:00:00 +0000\")\r\n\
             * 1 FETCH (UID 3 BODYSTRUCTURE (\"text\" \"plain\" NIL NIL NIL \"7bit\" 5 1))\r\n\
             A3 OK done\r\n",
            ") \"(".repeat(75)
        );
        let steps = [
            (
                "A1 EXAMINE \"Entw&APw-rfe\"\r\n",
                "* 2 EXISTS\r\nA1 OK [READ-ONLY] fine {5}\r\n",
            ),
            (
                "A2 UID SEARCH CHARSET UTF-8 UNDELETED SINCE 4-Dec-2026 FROM \"\\\"me\\\"\" SUBJECT {6}\r\n",
                "* 3 EXISTS\r\n+ go on\r\n",
            ),
            ("Grüß\r\n", "* SEARCH 3 9 5\r\n* SEARCH\r\nA2 OK done\r\n"),
            (
                "A3 UID FETCH 9,5,3 (UID ENVELOPE FLAGS INTERNALDATE BODYSTRUCTURE)\r\n",
                &fetched,
            ),
            (
                "A4 UID FETCH 3 (UID BODY.PEEK[1]<0.1024>)\r\n",
                "* 1 FETCH (BODY[1]<0> {5}\r\n a) b UID 3)\r\nA4 OK\r\n",
            ),
        ];
        let q = Query {
            folder: "Entwürfe".into(),
            from: " \"me\" ".into(),
            subject: "Grüß".into(),
            since: Some(datetime!(2026-12-04 00:00 UTC)),
            limit: 3,
            ..Query::default()
        };
        let found = on!(steps, |s| s.search(&q)).0.unwrap();
        let [new, old] = &found[..] else {
            panic!("{found:?}");
        };
        assert_eq!(
            (new.uid, new.date),
            (9, Some(datetime!(2026-12-14 10:00 UTC)))
        );
        assert_eq!(
            (old.uid, old.date, &old.flags[..]),
            (3, None, &["seen".to_owned()][..])
        );
        assert_eq!((old.subject.len(), old.snippet.as_str()), (300, "a) b"));
    }

    #[tokio::test]
    async fn refusals_have_the_words_of_the_server() {
        let steps = [("\r\n", "* BYE soon\r\nA1 NO [NONEXISTENT] Unknown\r\n")];
        let e = on!(steps, |s| s.message("Nope", 1, 10)).0.unwrap_err();
        assert!(e.is(Kind::NotFound));
        let words = "there is no folder \"Nope\"; list_folders shows the names";
        assert_eq!(e.to_string(), words);

        // Refused before the message was sent.
        let steps = [(" {3}\r\n", "A1 NO [OVERQUOTA] The mailbox is full\r\n")];
        let e = on!(steps, |s| s.append("Sent", b"a\r\n", false));
        let e = e.0.unwrap_err();
        assert!(e.is(Kind::Precondition));
        let words = "filing in \"Sent\" failed: the server says \"The mailbox is full\"";
        assert_eq!(e.to_string(), words);

        let steps = [("\r\n", "* 1 EXISTS\r\n")];
        let e = on!(steps, |s| s.message("INBOX", 1, 10)).0.unwrap_err();
        assert_eq!(e.kind(), None, "the connection is lost");
    }

    #[tokio::test]
    async fn a_copy_is_filed_and_removed() {
        let steps = [
            (" +0000\" {3}\r\n", "+ \r\n"),
            ("a\r\n\r\n", "A1 OK [APPENDUID 7 12] done\r\n"),
            (
                "A2 SELECT \"Drafts\"\r\n",
                "* OK [UIDVALIDITY 7] ok\r\nA2 OK\r\n",
            ),
            ("A3 UID STORE 12 +FLAGS.SILENT (\\Deleted)\r\n", "A3 OK\r\n"),
            (
                "A4 SELECT \"Drafts\"\r\n",
                "* OK [UIDVALIDITY 8] ok\r\nA4 OK\r\n",
            ),
        ];
        let work = async |s: &mut Session| {
            let copy = s.append("Drafts", b"a\r\n", true).await.unwrap();
            assert_eq!((copy.uid, copy.validity), (12, 7));
            s.remove("Drafts", copy).await.unwrap();
            s.remove("Drafts", copy).await.unwrap();
        };
        on!(steps, |s| work(&mut s));
    }

    #[tokio::test]
    async fn finds_the_special_folders() {
        let list = "* LIST (\\HasNoChildren) \"/\" Drafts\r\n\
            * LIST (\\NoSelect) \"/\" Gesendet\r\n\
            * LIST (\\drafts) \"/\" {3}\r\nA B\r\n\
            * LIST () NIL \"Gesendete Objekte\"\r\n\
            A1 OK\r\n";
        let steps = [("A1 LIST \"\" \"*\"\r\n", list)];
        let found = on!(steps, |s| s.special_folders()).0.unwrap();
        assert_eq!(found.drafts, "A B");
        assert_eq!(found.sent, "Gesendete Objekte");
    }

    #[tokio::test]
    async fn moves_without_move() {
        let steps = [
            ("SELECT \"INBOX\"\r\n", "A1 OK\r\n"),
            ("STATUS \"Trash\" (MESSAGES UNSEEN)\r\n", "A2 OK\r\n"),
            ("A3 UID COPY 5 \"Trash\"\r\n", "A3 OK\r\n"),
            ("A4 UID STORE 5 +FLAGS.SILENT (\\Deleted)\r\n", "A4 OK\r\n"),
        ];
        on!(steps, |s| s.move_to("INBOX", 5, "Trash")).0.unwrap();
    }
}
