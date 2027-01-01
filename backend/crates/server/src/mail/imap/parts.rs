//! What an IMAP server tells about a message: who wrote it, and its parts.

use mail_parser::DateTime;
use mailgate_core::kernel::Time;
use mailgate_core::mail::Attachment;

use super::text::{from_charset, header, unescape, utf8};
use super::value::Value;

/// The pieces a file name may come in.
const MAX_PIECES: usize = 100;

/// The headers of a message, as far as the server read them.
#[derive(Default)]
pub struct Envelope {
    pub date: Option<Time>,
    pub subject: String,
    pub from: Vec<String>,
    pub reply_to: Vec<String>,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    /// Without "<" and ">".
    pub in_reply_to: String,
    pub message_id: String,
}

impl Envelope {
    pub fn read(value: &Value) -> Envelope {
        let [
            date,
            subject,
            from,
            _,
            reply_to,
            to,
            cc,
            _,
            in_reply_to,
            id,
            ..,
        ] = value.list()
        else {
            return Envelope::default();
        };
        Envelope {
            date: parse_date(&date.text()),
            subject: header(subject.bytes()),
            from: addresses(from),
            reply_to: addresses(reply_to),
            to: addresses(to),
            cc: addresses(cc),
            in_reply_to: first_id(&in_reply_to.text()),
            message_id: first_id(&id.text()),
        }
    }
}

/// When the server got a message: "14-Dec-2026 10:00:00 +0100".
pub fn arrival(text: &str) -> Option<Time> {
    parse_date(&text.replacen('-', " ", 2))
}

/// Reads a date like "Mon, 14 Dec 2026 10:00:00 +0100".
fn parse_date(text: &str) -> Option<Time> {
    let date = DateTime::parse_rfc822(text).filter(DateTime::is_valid)?;
    Time::from_unix_timestamp(date.to_timestamp()).ok()
}

/// Writes addresses as "Name <mailbox@host>". The marks of a group have no
/// host and are left out.
fn addresses(list: &Value) -> Vec<String> {
    let addresses = list.list().iter().filter_map(|a| {
        let [name, _, mailbox, host] = a.list() else {
            return None;
        };
        let (name, mailbox, host) = (header(name.bytes()), mailbox.text(), host.text());
        match (mailbox.is_empty() || host.is_empty(), name.is_empty()) {
            (true, _) => None,
            (_, true) => Some(format!("{mailbox}@{host}")),
            _ => Some(format!("{name} <{mailbox}@{host}>")),
        }
    });
    addresses.collect()
}

fn first_id(text: &str) -> String {
    let id = text
        .split_once('<')
        .and_then(|(_, rest)| rest.split_once('>'));
    let id = id.map_or("", |(id, _)| id.trim());
    let whole = id.contains('@') && !id.contains(char::is_whitespace);
    if whole { id.to_owned() } else { String::new() }
}

/// One part of a message that is no container of others.
pub struct Part {
    /// Its number in the message, such as "2.1".
    pub id: String,
    /// In small letters, such as "text/plain".
    pub media: String,
    pub charset: String,
    /// In small letters.
    pub encoding: String,
    /// As it travels, with its encoding.
    pub size: u32,
    /// Empty if it has none.
    pub name: String,
    attached: bool,
}

/// What to show of a message.
pub struct Content {
    /// The text: text/plain, else text/html.
    pub text: Option<Part>,
    pub attachments: Vec<Attachment>,
}

impl Content {
    pub fn read(structure: &Value) -> Content {
        let is = |p: &Part, media: &str| !p.attached && p.media == media;
        let (texts, others): (Vec<_>, Vec<_>) = parts(structure)
            .into_iter()
            .partition(|p| is(p, "text/plain") || is(p, "text/html"));
        let others = others.into_iter().filter(|p| !is(p, "message/rfc822"));
        let attachments = others.map(|p| Attachment {
            id: p.id,
            name: match p.name.is_empty() {
                true => "unnamed".into(),
                false => p.name,
            },
            content_type: p.media,
            size: p.size.into(),
        });
        let plain = texts.iter().position(|p| p.media == "text/plain");
        Content {
            attachments: attachments.collect(),
            text: texts.into_iter().nth(plain.unwrap_or(0)),
        }
    }
}

/// Lists the parts of a BODYSTRUCTURE in their order.
pub fn parts(structure: &Value) -> Vec<Part> {
    let mut found = Vec::new();
    match structure.list() {
        [Value::List(_), ..] => collect(structure, "", &mut found),
        single => found.extend(read_part(single, "1".into())),
    }
    found
}

fn collect(multipart: &Value, prefix: &str, found: &mut Vec<Part>) {
    let children = multipart.list().iter();
    let children = children.take_while(|c| matches!(c, Value::List(_)));
    for (child, n) in children.zip(1..) {
        let id = format!("{prefix}{n}");
        match child.list() {
            [Value::List(_), ..] => collect(child, &format!("{id}."), found),
            single => found.extend(read_part(single, id)),
        }
    }
}

fn read_part(fields: &[Value], id: String) -> Option<Part> {
    let [kind, subtype, parameters, _, _, encoding, size, rest @ ..] = fields else {
        return None;
    };
    let media = format!("{}/{}", kind.text(), subtype.text()).to_lowercase();
    // What a text and a message have before the fields that all have.
    let own = match media.as_str() {
        "message/rfc822" => 3,
        m if m.starts_with("text/") => 1,
        _ => 0,
    };
    let (disposition, details) = match rest.get(own + 1).map(Value::list) {
        Some([disposition, details, ..]) => (disposition.text(), details.list()),
        _ => (String::new(), &[][..]),
    };
    let mut name = parameter(details, "filename");
    if name.is_empty() {
        name = parameter(parameters.list(), "name");
    }
    Some(Part {
        id,
        charset: parameter(parameters.list(), "charset"),
        encoding: encoding.text().to_lowercase(),
        size: size.number(),
        attached: disposition.eq_ignore_ascii_case("attachment") || !name.is_empty(),
        name,
        media,
    })
}

/// Finds a parameter; empty if there is none. RFC 2231 has more forms for it:
/// `filename*` with "utf-8''gr%C3%BC.pdf", and pieces, `filename*0*`.
fn parameter(list: &[Value], key: &str) -> String {
    let get = |key: String| {
        let found = list.as_chunks().0.iter().find(|[name, _]| name.is(&key));
        found.map(|[_, value]| value.bytes())
    };
    let form = |key: String| {
        let coded = get(format!("{key}*")).map(|value| (true, value));
        coded.or_else(|| get(key).map(|value| (false, value)))
    };
    let whole = get(format!("{key}*")).map(|value| (true, value));
    let pieces = (0..MAX_PIECES).map_while(|n| form(format!("{key}*{n}")));
    let mut pieces = whole.into_iter().chain(pieces).peekable();
    if pieces.peek().is_none() {
        return get(key.into()).map(header).unwrap_or_default();
    }
    let (mut charset, mut bytes) = (String::new(), Vec::new());
    for (at, (coded, mut value)) in pieces.enumerate() {
        let mut marks = value.splitn(3, |b| *b == b'\'');
        if at == 0
            && coded
            && let (Some(label), Some(_), Some(text)) = (marks.next(), marks.next(), marks.next())
        {
            (charset, value) = (utf8(label), text);
        }
        match coded {
            true => bytes.extend(unescape(value, b'%')),
            false => bytes.extend(value),
        }
    }
    from_charset(&charset, &bytes).unwrap_or_else(|| utf8(&bytes))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use time::macros::datetime;

    use super::*;
    use crate::mail::imap::value::values;

    fn read(s: &str) -> Value {
        values(s.replace('\n', " ").as_bytes(), VecDeque::new()).remove(0)
    }

    #[test]
    fn envelope() {
        let e = Envelope::read(&read(
            r#"("Mon, 14 Dec 2026 10:00:00 +0100 (CET)" "=?utf-8?Q?Gr=C3=BC=C3=9Fe?="
            (("=?utf-8?Q?J=C3=BCrgen?=" NIL "j" "example.org")) NIL
            ((NIL NIL "reply" "example.org"))
            ((NIL NIL "friends" NIL)("Anna" NIL "anna" "example.org")(NIL NIL NIL NIL))
            NIL NIL "<1@example.org> <2@example.org>" "<3@example.org>")"#,
        ));
        assert_eq!(e.date, Some(datetime!(2026-12-14 09:00 UTC)));
        assert_eq!(e.subject, "Grüße");
        assert_eq!(e.from, ["Jürgen <j@example.org>"]);
        assert_eq!(e.reply_to, ["reply@example.org"]);
        assert_eq!(e.to, ["Anna <anna@example.org>"]);
        assert!(e.cc.is_empty());
        let ids = (e.in_reply_to.as_str(), e.message_id.as_str());
        assert_eq!(ids, ("1@example.org", "3@example.org"));
    }

    #[test]
    fn dates() {
        let want = Some(datetime!(2026-12-04 10:00 UTC));
        assert_eq!(arrival("04-Dec-2026 12:00:00 +0200"), want);
        assert_eq!(arrival(" 4-Dec-2026 05:00:00 -0500"), want);
        assert_eq!(parse_date("Fri, 4 Dec 26 05:00:00 EST"), want);
        assert_eq!(parse_date("yesterday"), None);
        assert_eq!(parse_date(""), None);
    }

    #[test]
    fn content() {
        let c = Content::read(&read(
            r#"(((("TEXT" "HTML" ("CHARSET" "utf-8") NIL NIL "7BIT" 20 1 NIL NIL NIL NIL)
            ("text" "plain" ("charset" "latin1") NIL NIL "Quoted-Printable" 30 2) "ALTERNATIVE")
            ("image" "png" NIL "<logo>" NIL "base64" 400 NIL ("inline" NIL) NIL) "RELATED")
            ("text" "csv" ("name" "=?utf-8?Q?=C3=A4.csv?=") NIL NIL "7bit" 5 1 NIL NIL)
            ("text" "plain" NIL NIL NIL "7bit" 5 1 NIL ("attachment" NIL))
            ("message" "rfc822" NIL NIL NIL "7bit" 99 (NIL) ("text" "plain") 3 NIL NIL)
            ("message" "rfc822" NIL NIL NIL "7bit" 99 (NIL) ("text" "plain") 3 NIL
            ("attachment" ("FileName" "old.eml")))
            "MIXED" ("boundary" "x"))"#,
        ));
        let text = c.text.unwrap();
        assert_eq!(text.id, "1.1.2");
        assert_eq!(text.charset, "latin1");
        assert_eq!(text.encoding, "quoted-printable");
        let listed = c.attachments.iter();
        let listed = listed.map(|a| (&a.id[..], &a.name[..], &a.content_type[..], a.size));
        let want = [
            ("1.2", "unnamed", "image/png", 400),
            ("2", "ä.csv", "text/csv", 5),
            ("3", "unnamed", "text/plain", 5),
            ("5", "old.eml", "message/rfc822", 99),
        ];
        assert_eq!(listed.collect::<Vec<_>>(), want);

        let single = r#"("text" "html" NIL NIL NIL NIL 5 1)"#;
        assert_eq!(Content::read(&read(single)).text.unwrap().id, "1");
    }

    #[test]
    fn names_of_rfc_2231() {
        for (list, want) in [
            (
                r#"("filename" "gr_.pdf" "filename*" "utf-8''gr%C3%BC.pdf")"#,
                "grü.pdf",
            ),
            (r#"("FILENAME*" "iso-8859-1'de'%FC.pdf")"#, "ü.pdf"),
            (
                r#"("filename*1*" "%BC" "filename*0*" "utf-8''gr%C3" "filename*2" "%20.pdf")"#,
                "grü%20.pdf",
            ),
            (
                r#"("filename*0" "a long" "filename*1" " name")"#,
                "a long name",
            ),
            (r#"("size" "3")"#, ""),
        ] {
            assert_eq!(parameter(read(list).list(), "filename"), want);
        }
    }
}
