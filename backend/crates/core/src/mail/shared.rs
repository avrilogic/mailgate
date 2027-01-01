//! Files that are too large for a mail: mailgate keeps them, and the mail has
//! a link.

use std::fmt::Write;

use crate::kernel::{Actor, Duration, Error, Kind, Result, Time, Uuid, refusal};

use super::{AttachmentInfo, Content, Draft, Limits};

/// A file behind a link, as it is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedData {
    /// The file as the draft names it, with the same id.
    pub info: AttachmentInfo,
    pub draft_id: Uuid,
    pub account_id: Uuid,
    pub version: i64,
    /// The secret part of the link. It is kept as it is, because every copy of
    /// the draft needs the same link.
    pub token: String,
    /// The name of the bytes in `Files`.
    pub file: Uuid,
    /// These two are what the mail promises. Settings that change later do not
    /// change them.
    pub keep_days: i32,
    pub keep_after_days: i32,
    pub expires_at: Time,
    /// The bytes sent since the last complete download.
    pub served: i64,
    pub downloads: i32,
    pub downloaded_at: Option<Time>,
    pub ended_at: Option<Time>,
}

/// How long after midnight UTC a last day ends: it is then over everywhere on
/// earth.
const DAY_REST: Duration = Duration::hours(36);

impl SharedData {
    /// The last day the file can be downloaded, as the mail and the app name
    /// it.
    pub fn last_day(&self) -> Time {
        self.expires_at - DAY_REST
    }
}

/// The end of the day that is so many days from now.
fn last_moment(now: Time, days: i32) -> Time {
    let midnight = now.to_offset(time::UtcOffset::UTC).truncate_to_day();
    midnight + Duration::days(days.into()) + DAY_REST
}

/// The aggregate.
#[derive(Clone, Debug)]
pub struct SharedFile(SharedData);

impl SharedFile {
    /// Rebuilds a stored file; only stores call it.
    pub fn restore(d: SharedData) -> SharedFile {
        SharedFile(d)
    }

    pub fn data(&self) -> &SharedData {
        &self.0
    }

    /// Puts a file of a draft behind a link.
    pub fn new(
        a: AttachmentInfo,
        d: &Draft,
        file: Uuid,
        token: String,
        l: &Limits,
        now: Time,
    ) -> SharedFile {
        SharedFile(SharedData {
            info: a,
            draft_id: d.0.id,
            account_id: d.0.account_id,
            version: 1,
            token,
            file,
            keep_days: l.keep_days,
            keep_after_days: l.keep_after_days,
            expires_at: last_moment(now, l.keep_days),
            served: 0,
            downloads: 0,
            downloaded_at: None,
            ended_at: None,
        })
    }

    /// Whether the link works.
    pub fn available(&self, now: Time) -> bool {
        self.0.ended_at.is_none() && now < self.0.expires_at
    }

    /// Starts the time over, because a message with the link is written now.
    /// Downloads until then were not by its recipients.
    pub fn renew(&mut self, now: Time) -> Result<()> {
        if !self.available(now) {
            return Err(self.gone());
        }
        self.0.expires_at = last_moment(now, self.0.keep_days);
        (self.0.served, self.0.downloads, self.0.downloaded_at) = (0, 0, None);
        Ok(())
    }

    fn gone(&self) -> Error {
        refusal(
            Kind::Precondition,
            format!(
                "the file {:?} can no longer be downloaded; take it off the draft and attach it again",
                self.0.info.name
            ),
        )
    }

    /// Notes that `n` bytes went out in one answer, up to the end of the file
    /// or not. A download that broke off and went on counts as one; the first
    /// complete one may end the file's time earlier.
    pub fn sent(&mut self, n: i64, to_end: bool, now: Time) {
        let f = &mut self.0;
        f.served += n;
        if !to_end || f.served < f.info.size {
            return;
        }
        f.served = 0;
        f.downloads += 1;
        if f.downloaded_at.is_none() {
            f.downloaded_at = Some(now);
            f.expires_at = f.expires_at.min(last_moment(now, f.keep_after_days));
        }
    }

    /// Stops sharing the file. The mail may be with its recipients, so only the
    /// owner may.
    pub fn end(&mut self, actor: &Actor, now: Time) -> Result<()> {
        if actor.agent() {
            return Err(refusal(
                Kind::Forbidden,
                "only the owner can stop sharing a file",
            ));
        }
        if !self.available(now) {
            return Err(refusal(
                Kind::Precondition,
                format!("the file {:?} is no longer shared", self.0.info.name),
            ));
        }
        self.0.ended_at = Some(now);
        Ok(())
    }
}

/// What a message says about a file it does not carry.
#[derive(Clone, Debug)]
pub struct Link {
    pub url: String,
    pub file: SharedData,
}

/// Writes a number of bytes as people read it.
pub fn size(n: i64) -> String {
    let (unit, name) = match n >= 1 << 30 {
        true => (1i64 << 30, "GB"),
        false => (1i64 << 20, "MB"),
    };
    let number = format!("{:.1}", n as f64 / unit as f64);
    format!("{} {name}", number.strip_suffix(".0").unwrap_or(&number))
}

/// Writes a day, such as "2 January 2027".
pub fn day(d: Time) -> String {
    format!("{} {} {}", d.day(), d.month(), d.year())
}

/// The languages mailgate writes its few words of a message in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Language {
    English,
    German,
}

const GERMAN: &[&str] = &[
    "und", "der", "das", "ist", "ich", "sie", "nicht", "mit", "für", "anbei", "hallo", "grüße",
    "wir", "den", "ein", "eine", "im", "zu", "auf", "dir", "ihnen", "wie", "viele",
];
const ENGLISH: &[&str] = &[
    "and", "the", "is", "i", "you", "not", "with", "for", "attached", "hi", "hello", "regards",
    "we", "a", "to", "of", "as", "your", "this", "are",
];

impl Language {
    /// Tells the language of a mail by its small words, so a German mail gets
    /// German lines. Every other language gets English ones.
    fn of(text: &str) -> Language {
        let (mut german, mut english) = (0, 0);
        for word in text.to_lowercase().split(|c: char| !c.is_alphabetic()) {
            german += usize::from(GERMAN.contains(&word));
            english += usize::from(ENGLISH.contains(&word));
        }
        match german > english {
            true => Language::German,
            false => Language::English,
        }
    }

    /// Until when a file is there.
    fn terms(self, f: &SharedData) -> String {
        const MONTHS: [&str; 12] = [
            "Januar",
            "Februar",
            "März",
            "April",
            "Mai",
            "Juni",
            "Juli",
            "August",
            "September",
            "Oktober",
            "November",
            "Dezember",
        ];
        let (last, n) = (f.last_day(), f.keep_after_days);
        let mut out = match self {
            Language::English => format!("Available until {}", day(last)),
            Language::German => {
                let month = MONTHS[usize::from(u8::from(last.month())) - 1];
                format!("Verfügbar bis {}. {month} {}", last.day(), last.year())
            }
        };
        if n < f.keep_days {
            out += &match (self, n) {
                (Language::English, 1) => ", at most 1 day after the first download".to_owned(),
                (Language::English, n) => format!(", at most {n} days after the first download"),
                (Language::German, 1) => ", höchstens 1 Tag nach dem ersten Download".to_owned(),
                (Language::German, n) => {
                    format!(", höchstens {n} Tage nach dem ersten Download")
                }
            };
        }
        out + "."
    }
}

/// Makes words safe to stand in HTML.
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&#34;")
        .replace('\'', "&#39;")
}

/// The text and the HTML of a message with its links.
pub(super) fn with_links(c: &Content, links: &[Link]) -> (String, String) {
    if links.is_empty() {
        return (c.text.clone(), c.html.clone());
    }
    let language = Language::of(&format!("{} {}", c.subject, c.text));
    let mut text = c.text.trim_end_matches([' ', '\r', '\n']).to_owned();
    let mut lines = String::new();
    for (i, l) in links.iter().enumerate() {
        let (name, size) = (&l.file.info.name, size(l.file.info.size));
        let _ = write!(text, "\n\nDownload: {name} ({size})\n{}", l.url);
        let (url, name) = (escape(&l.url), escape(name));
        let _ = write!(
            lines,
            r#"<p style="margin:0 0 4px"><a href="{url}"><b>{name}</b></a> ({size})</p>"#
        );
        // Once for all, as long as it is the same.
        let terms = language.terms(&l.file);
        if links.get(i + 1).map(|next| language.terms(&next.file)) != Some(terms.clone()) {
            let _ = write!(text, "\n{terms}");
            let _ = write!(
                lines,
                r#"<p style="margin:0 0 4px;font-size:13px;color:#57606a">{terms}</p>"#
            );
        }
    }
    text.push('\n');
    let mut html = c.html.clone();
    if !html.is_empty() {
        let end = html.to_ascii_lowercase().rfind("</body>");
        let wrapped = format!(
            r#"<div style="margin:24px 0 0;padding:12px 16px;border:1px solid #d0d7de;border-radius:6px;font-family:sans-serif;font-size:14px">{lines}</div>"#
        );
        html.insert_str(end.unwrap_or(html.len()), &wrapped);
    }
    (text, html)
}

#[cfg(test)]
pub(super) mod tests {
    use time::macros::{date, datetime};

    use super::super::draft::tests::draft_in;
    use super::super::mailbox::tests::{mailbox, settings};
    use super::super::{DraftState, Upload};
    use super::*;

    pub const LIMITS: Limits = Limits {
        file: 15 << 20,
        link: 2 << 30,
        space: 20 << 30,
        keep_days: 30,
        keep_after_days: 7,
    };
    const NOW: Time = datetime!(2026-12-29 12:00 UTC);

    fn draft(state: DraftState) -> Draft {
        draft_in(&mailbox(settings()).unwrap(), state)
    }

    fn file(now: Time) -> SharedFile {
        let a = AttachmentInfo {
            name: "backup.zip".into(),
            size: 1000,
            link: true,
            ..Default::default()
        };
        let d = draft(DraftState::Draft);
        SharedFile::new(a, &d, Uuid::nil(), "token".into(), &LIMITS, now)
    }

    #[test]
    fn times() {
        let now = datetime!(2026-12-29 23:30 +1);
        let mut f = file(now);
        assert_eq!(f.data().last_day().date(), date!(2027 - 01 - 28));
        // Where the day ends last, at UTC-12, it is still the last day.
        let end = datetime!(2027-01-28 23:59:59 -12);
        assert!(f.available(end) && !f.available(end + Duration::SECOND));
        // Sent a week later, the time starts over, and downloads until then do
        // not count.
        f.sent(1000, true, now);
        f.renew(now + Duration::WEEK).unwrap();
        let d = f.data();
        assert_eq!(d.last_day().date(), date!(2027 - 02 - 04));
        assert_eq!((d.downloads, d.downloaded_at), (0, None));
        let end = d.expires_at;
        assert!(f.renew(end).unwrap_err().is(Kind::Precondition));
    }

    #[test]
    fn downloads() {
        type Parts = &'static [(i64, bool)];
        let cases: [(&str, Parts, i32); 8] = [
            ("complete", &[(1000, true)], 1),
            ("broken off", &[(999, false)], 0),
            ("broken off and resumed", &[(600, false), (400, true)], 1),
            ("only the end", &[(10, true)], 0),
            (
                "again and again",
                &[(600, false), (600, false), (600, false)],
                0,
            ),
            ("twice", &[(1000, true), (1000, true)], 2),
            (
                "complete, then the end again",
                &[(1000, true), (10, true)],
                1,
            ),
            (
                "broken off, then from the start",
                &[(600, false), (1000, true)],
                1,
            ),
        ];
        for (name, parts, want) in cases {
            let mut f = file(NOW);
            for (n, to_end) in parts {
                f.sent(*n, *to_end, NOW);
            }
            let last = if want > 0 {
                date!(2027 - 01 - 05)
            } else {
                date!(2027 - 01 - 28)
            };
            let d = f.data();
            assert_eq!((d.downloads, d.last_day().date()), (want, last), "{name}");
        }
        // A late download does not make the time longer, a second one neither.
        let mut f = file(NOW);
        let late = NOW + Duration::days(28);
        f.sent(1000, true, late);
        f.sent(1000, true, late + Duration::DAY);
        assert_eq!(f.data().last_day().date(), date!(2027 - 01 - 28));
        assert_eq!(f.data().downloaded_at, Some(late));
    }

    #[test]
    fn stop_sharing() {
        let mut f = file(NOW);
        let agent = Actor {
            connection: Some(Uuid::nil()),
            ..Default::default()
        };
        assert!(f.end(&agent, NOW).unwrap_err().is(Kind::Forbidden));
        assert!(f.available(NOW));
        let sent = draft(DraftState::Sent);
        let refused = |e: Error| assert!(e.is(Kind::Precondition), "{e}");
        refused(sent.check_delete(&[f.clone()], NOW).unwrap_err());
        draft(DraftState::Draft)
            .check_delete(&[f.clone()], NOW)
            .unwrap();
        let owner = Actor::default();
        f.end(&owner, NOW).unwrap();
        assert!(!f.available(NOW));
        refused(f.end(&owner, NOW).unwrap_err());
        refused(f.renew(NOW).unwrap_err());
        sent.check_delete(&[f], NOW).unwrap();
    }

    /// Where a file goes depends on the size that is known before it comes.
    #[test]
    fn upload_for_a_link() {
        let file = Uuid::from_u128(7);
        let upload = |announced| {
            let new = (Uuid::nil(), "a.bin", "", announced, "");
            Upload::new(
                new.0,
                &Actor::default(),
                vec![],
                new.1,
                new.2,
                new.3,
                new.4,
                &LIMITS,
                NOW,
            )
            .unwrap()
        };
        let sum = "00".repeat(32);
        const LARGE: i64 = 100 << 20;
        for (name, announced, size, want, most) in [
            ("small", 0, Some(15 << 20), None, 15 << 20),
            ("large", 0, Some(LARGE), Some(file), LARGE),
            ("size not known", 0, None, None, 15 << 20),
            ("only announced", LARGE, None, Some(file), LARGE),
            ("the largest of all", 0, Some(2 << 30), Some(file), 2 << 30),
        ] {
            let mut u = upload(announced);
            u.receive(size, file, &LIMITS, NOW).unwrap();
            assert_eq!(u.data().file, want, "{name}");
            assert!(u.fits(most, &LIMITS).is_ok(), "{name}");
            let e = u.fits(most + 1, &LIMITS).unwrap_err().error;
            assert!(e.is(Kind::Invalid), "{name}, one byte more: {e}");
            u.received(&Default::default(), most, sum.clone(), &LIMITS, NOW)
                .unwrap();
            let (f, at) = u.take(Uuid::nil(), "", NOW).unwrap();
            assert_eq!((f.link, at), (want.is_some(), want), "{name}");
            assert_eq!((u.data().file, u.data().reserved), (None, 0), "{name}");
        }
        let mut u = upload(0);
        let e = u
            .receive(Some((2 << 30) + 1), file, &LIMITS, NOW)
            .unwrap_err();
        assert!(e.error.to_string().contains("larger than 2 GB"));
        // It gives up its file when it fails, and shows signs of life until
        // then.
        u.receive(Some(LARGE), file, &LIMITS, NOW).unwrap();
        assert!(!u.alive(NOW + Duration::seconds(59)) && u.alive(NOW + Duration::MINUTE));
        u.failed();
        assert_eq!((u.data().file, u.data().reserved), (None, 0));
    }

    fn link(name: &str, size: i64, keep_days: i32, keep_after_days: i32) -> Link {
        let a = AttachmentInfo {
            name: name.into(),
            size,
            ..Default::default()
        };
        let l = Limits {
            keep_days,
            keep_after_days,
            ..LIMITS
        };
        let f = SharedFile::new(
            a,
            &draft(DraftState::Draft),
            Uuid::nil(),
            "T".into(),
            &l,
            NOW,
        );
        Link {
            url: "https://m.test/f/T".into(),
            file: f.0,
        }
    }

    #[test]
    fn links_in_the_mail() {
        const MB: i64 = 1 << 20;
        let cases = [
            ("Hi\n", vec![], "Hi\n"),
            (
                "Hi Anna,\n\nthe backup is attached.\n\nJean\n",
                vec![link("backup.zip", 3 << 29, 30, 7)],
                "Hi Anna,\n\nthe backup is attached.\n\nJean\n\nDownload: backup.zip (1.5 GB)\nhttps://m.test/f/T\nAvailable until 28 January 2027, at most 7 days after the first download.\n",
            ),
            (
                "Hallo Anna,\n\nanbei die Fotos und das Video.",
                vec![
                    link("a.zip", 100 * MB, 60, 1),
                    link("b.mp4", 20 * MB + (200 << 10), 60, 1),
                ],
                "Hallo Anna,\n\nanbei die Fotos und das Video.\n\nDownload: a.zip (100 MB)\nhttps://m.test/f/T\n\nDownload: b.mp4 (20.2 MB)\nhttps://m.test/f/T\nVerfügbar bis 27. Februar 2027, höchstens 1 Tag nach dem ersten Download.\n",
            ),
            (
                "The file",
                vec![link("a.zip", 100 * MB, 7, 7)],
                "The file\n\nDownload: a.zip (100 MB)\nhttps://m.test/f/T\nAvailable until 5 January 2027.\n",
            ),
        ];
        for (before, links, after) in cases {
            let c = Content {
                text: before.into(),
                ..Default::default()
            };
            assert_eq!(with_links(&c, &links), (after.into(), String::new()));
        }
        let c = Content {
            text: "Hi".into(),
            html: "<html><body><p>Hi</p></BODY></html>".into(),
            ..Default::default()
        };
        let (_, html) = with_links(&c, &[link("<img src=x>\".zip", 100 * MB, 30, 7)]);
        assert!(html.contains("<p>Hi</p><div"), "{html}");
        assert!(html.ends_with("</div></BODY></html>"), "{html}");
        let file = r#"<a href="https://m.test/f/T"><b>&lt;img src=x&gt;&#34;.zip</b></a> (100 MB)"#;
        assert!(html.contains(file), "{html}");
    }
}
