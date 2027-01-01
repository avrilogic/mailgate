//! Tickets for files on their way to a draft.

use crate::kernel::{Actor, Duration, Error, Kind, Result, Time, Uuid, refusal};

use super::attachment::file_type;
use super::mailbox::words;
use super::{AttachmentInfo, Limits, TooLarge, file_name};

/// How far a file on its way to a draft is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadState {
    /// Waits for the bytes.
    Open,
    /// A transfer runs.
    Receiving,
    /// Complete and checked, ready for a draft.
    Stored,
    /// On a draft; it serves no second one.
    Used,
}

words!(UploadState {
    Open = "open",
    Receiving = "receiving",
    Stored = "stored",
    Used = "used",
});

/// How long the token takes a file.
const OPEN_FOR: Duration = Duration::minutes(30);
/// How long a received file waits for a draft.
const STORED_FOR: Duration = Duration::hours(24);
/// How long a transfer may show no sign of life. After it the transfer counts
/// as dead, e.g. because the service was replaced meanwhile, and the same token
/// may try again.
pub const RECEIVE_LIMIT: Duration = Duration::minutes(10);
/// How often a running transfer gives such a sign.
const ALIVE_EVERY: Duration = Duration::minutes(1);

/// Why a file was not taken. HTTP has a status of its own for two of the
/// reasons.
#[derive(Debug)]
pub struct NotReceived {
    pub why: Why,
    pub error: Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// It is over the limit.
    TooLarge,
    /// The sender went away before the file was complete.
    Cut,
    /// What `error` says.
    Refused,
}

impl NotReceived {
    pub(super) fn cut() -> NotReceived {
        let words = "the transfer broke off before the file was complete; send it again";
        NotReceived {
            why: Why::Cut,
            error: refusal(Kind::Invalid, words),
        }
    }
}

impl From<Error> for NotReceived {
    fn from(error: Error) -> NotReceived {
        let why = Why::Refused;
        NotReceived { why, error }
    }
}

impl From<TooLarge> for NotReceived {
    fn from(e: TooLarge) -> NotReceived {
        NotReceived {
            why: Why::TooLarge,
            error: e.into(),
        }
    }
}

/// An upload as it is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadData {
    pub id: Uuid,
    pub account_id: Uuid,
    pub connection: Option<Uuid>,
    pub version: i64,
    /// All that is kept of the token.
    pub token_hash: Vec<u8>,
    pub name: String,
    pub content_type: String,
    /// What was announced; 0 if nothing was.
    pub want_size: i64,
    /// What was announced, in hex; empty if nothing was.
    pub want_sha256: String,
    pub size: i64,
    pub sha256: String,
    pub state: UploadState,
    /// Counts the transfers, from 1.
    pub attempt: i32,
    /// Where the bytes go or are if the file is meant for a link; none if they
    /// are in the database.
    pub file: Option<Uuid>,
    /// The room `file` takes.
    pub reserved: i64,
    /// The start or the last sign of life of the transfer.
    pub receiving_since: Option<Time>,
    pub created_at: Time,
    pub expires_at: Time,
}

/// A ticket for one file: whoever holds its token may put the file here once,
/// and the account may put it on one draft.
#[derive(Clone, Debug)]
pub struct Upload(UploadData);

/// What a sender says about the file it sends.
#[derive(Clone, Debug, Default)]
pub struct Incoming {
    /// None if the sender did not say.
    pub size: Option<i64>,
    /// The name of a file a person picked. Empty keeps what the ticket says.
    pub name: String,
    pub content_type: String,
}

impl Upload {
    /// Rebuilds an upload; only stores call it.
    pub fn restore(d: UploadData) -> Upload {
        Upload(d)
    }

    pub fn data(&self) -> &UploadData {
        &self.0
    }

    /// Makes a ticket. `size` (0 if unknown) and `sum` are optional; when given,
    /// only that very file is taken.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: Uuid,
        actor: &Actor,
        token_hash: Vec<u8>,
        name: &str,
        content_type: &str,
        size: i64,
        sum: &str,
        l: &Limits,
        now: Time,
    ) -> Result<Upload> {
        let name = file_name(name)?;
        if size < 0 {
            return Err(refusal(
                Kind::Invalid,
                "size must be the number of bytes of the file",
            ));
        }
        l.check(size)?;
        let sum = sum.trim().to_lowercase();
        let hex = sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit());
        if !sum.is_empty() && !hex {
            return Err(refusal(
                Kind::Invalid,
                "sha256 must be 64 hexadecimal digits, as sha256sum prints them",
            ));
        }
        Ok(Upload(UploadData {
            id,
            account_id: actor.id,
            connection: actor.connection,
            version: 1,
            token_hash,
            content_type: file_type(&name, content_type),
            name,
            want_size: size,
            want_sha256: sum,
            size: 0,
            sha256: String::new(),
            state: UploadState::Open,
            attempt: 0,
            file: None,
            reserved: 0,
            receiving_since: None,
            created_at: now,
            expires_at: now + OPEN_FOR,
        }))
    }

    /// Says that the store wrote it once more.
    pub fn saved(&mut self) {
        self.0.version += 1;
    }

    fn gone(&self) -> Error {
        refusal(
            Kind::NotFound,
            "there is no such upload, or it has expired; make a new one with create_upload",
        )
    }

    /// Starts a transfer of `size` bytes. A file for a link is kept as `file`.
    pub fn receive(
        &mut self,
        size: Option<i64>,
        file: Uuid,
        l: &Limits,
        now: Time,
    ) -> std::result::Result<(), NotReceived> {
        let refused = |msg: &str| Err(refusal(Kind::Precondition, msg).into());
        let u = &self.0;
        if now >= u.expires_at {
            return Err(self.gone().into());
        }
        match u.state {
            UploadState::Open => {}
            UploadState::Receiving => {
                if u.receiving_since
                    .is_some_and(|since| now - since < RECEIVE_LIMIT)
                {
                    return refused("this upload is receiving a file right now");
                }
            }
            UploadState::Stored | UploadState::Used => {
                return refused(
                    "this upload already has its file; for another one use create_upload again",
                );
            }
        }
        let size = size.unwrap_or(u.want_size);
        l.check(size)?;
        let u = &mut self.0;
        (u.file, u.reserved) = match l.as_link(size) {
            true => (Some(file), size),
            false => (None, 0),
        };
        (u.state, u.receiving_since) = (UploadState::Receiving, Some(now));
        u.attempt += 1;
        Ok(())
    }

    /// Refuses more bytes than the running transfer may have.
    pub(super) fn fits(&self, size: i64, l: &Limits) -> std::result::Result<(), NotReceived> {
        if self.0.file.is_some() {
            let most = self.0.reserved;
            if size > most {
                let words = format!("the file is larger than announced ({most} bytes)");
                return Err(refusal(Kind::Invalid, words).into());
            }
        } else if size > l.file {
            // Had the size been known, the file would be meant for a link.
            return Err(TooLarge {
                limit: l.file,
                unsized_: l.link > 0,
            }
            .into());
        }
        Ok(())
    }

    /// Notes that the running transfer moves, and tells whether it is time to
    /// save that.
    pub fn alive(&mut self, now: Time) -> bool {
        let since = self.0.receiving_since;
        let quiet = self.0.state != UploadState::Receiving
            || since.is_some_and(|since| now - since < ALIVE_EVERY);
        if !quiet {
            self.0.receiving_since = Some(now);
        }
        !quiet
    }

    /// Ends a transfer that arrived complete. A file that is not the announced
    /// one is refused.
    pub fn received(
        &mut self,
        incoming: &Incoming,
        size: i64,
        sum: String,
        l: &Limits,
        now: Time,
    ) -> std::result::Result<(), NotReceived> {
        let invalid = |msg: String| Err(refusal(Kind::Invalid, msg).into());
        if self.0.state != UploadState::Receiving {
            let words = "this upload is not receiving a file";
            return Err(refusal(Kind::Precondition, words).into());
        }
        if size == 0 {
            return invalid("the file is empty".into());
        }
        self.fits(size, l)?;
        let u = &mut self.0;
        if u.want_size > 0 && size != u.want_size {
            return invalid(format!(
                "the size does not match: announced {} bytes, received {size}",
                u.want_size
            ));
        }
        if !u.want_sha256.is_empty() && sum != u.want_sha256 {
            return invalid(
                "the SHA-256 does not match the announced one: another file, or changed on the way"
                    .into(),
            );
        }
        if !incoming.name.is_empty() {
            u.name = file_name(&incoming.name)?;
            u.content_type = file_type(&u.name, &incoming.content_type);
        }
        (u.state, u.size, u.sha256) = (UploadState::Stored, size, sum);
        (u.receiving_since, u.expires_at) = (None, now + STORED_FOR);
        Ok(())
    }

    /// Ends a transfer that did not work out. The token stays good.
    pub fn failed(&mut self) {
        let u = &mut self.0;
        if u.state == UploadState::Receiving {
            (u.state, u.receiving_since) = (UploadState::Open, None);
            (u.file, u.reserved) = (None, 0);
        }
    }

    /// Hands the file to a draft, once. An empty name keeps the upload's. The
    /// second value is where the bytes are if the file goes out as a link.
    pub fn take(
        &mut self,
        id: Uuid,
        name: &str,
        now: Time,
    ) -> Result<(AttachmentInfo, Option<Uuid>)> {
        let u = &mut self.0;
        if u.state == UploadState::Used {
            return Err(refusal(
                Kind::Precondition,
                "this upload is on a draft already; for another copy use create_upload again",
            ));
        }
        if now >= u.expires_at {
            return Err(self.gone());
        }
        if u.state != UploadState::Stored {
            return Err(refusal(
                Kind::Precondition,
                "this upload has no file yet; run its curl command first, or let the user open browser_url",
            ));
        }
        let f = AttachmentInfo {
            id,
            name: match name {
                "" => u.name.clone(),
                name => file_name(name)?,
            },
            content_type: u.content_type.clone(),
            size: u.size,
            sha256: u.sha256.clone(),
            link: u.file.is_some(),
        };
        (u.state, u.reserved) = (UploadState::Used, 0);
        Ok((f, u.file.take()))
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    const NOW: Time = datetime!(2026-12-29 12:00 UTC);
    const LIMITS: Limits = Limits {
        file: 15 << 20,
        link: 0,
        space: 0,
        keep_days: 0,
        keep_after_days: 0,
    };

    fn new(name: &str, content_type: &str, size: i64, sum: &str) -> Result<Upload> {
        let (id, actor) = (Uuid::nil(), Actor::default());
        Upload::new(
            id,
            &actor,
            b"hash".to_vec(),
            name,
            content_type,
            size,
            sum,
            &LIMITS,
            NOW,
        )
    }

    fn sum() -> String {
        "00".repeat(32)
    }

    type Act = fn(&mut Upload, Time) -> std::result::Result<(), NotReceived>;
    const RECEIVE: Act = |u, now| u.receive(None, Uuid::nil(), &LIMITS, now);
    const RECEIVED: Act = |u, now| u.received(&Incoming::default(), 5, sum(), &LIMITS, now);
    const FAILED: Act = |u, _| {
        u.failed();
        Ok(())
    };
    const USE: Act = |u, now| Ok(u.take(Uuid::nil(), "", now).map(|_| ())?);

    /// Every action in every state.
    #[test]
    fn states() {
        use UploadState::*;
        let now = NOW + Duration::MINUTE;
        // What each action makes of open, receiving, stored, used.
        for (name, act, results) in [
            ("receive", RECEIVE, [Some(Receiving), None, None, None]),
            ("received", RECEIVED, [None, Some(Stored), None, None]),
            (
                "failed",
                FAILED,
                [Some(Open), Some(Open), Some(Stored), Some(Used)],
            ),
            ("use", USE, [None, None, Some(Used), None]),
        ] {
            for (state, want) in UploadState::ALL.iter().zip(results) {
                let mut u = new("a.pdf", "", 0, "").unwrap();
                (u.0.state, u.0.receiving_since) = (*state, Some(now));
                let done = act(&mut u, now);
                assert_eq!(u.0.state, want.unwrap_or(*state), "{name} in {state}");
                match (done, want) {
                    (Ok(()), Some(_)) => {}
                    (Err(e), None) => assert!(e.error.is(Kind::Precondition), "{name} in {state}"),
                    (done, _) => panic!("{name} in {state}: {done:?}"),
                }
            }
        }
    }

    #[test]
    fn times() {
        let mut u = new("a.pdf", "", 0, "").unwrap();
        let e = RECEIVE(&mut u, NOW + OPEN_FOR).unwrap_err().error;
        assert!(e.is(Kind::NotFound), "expired ticket: {e}");
        RECEIVE(&mut u, NOW).unwrap();
        // A transfer nobody ended counts as dead after a while.
        let late = NOW + RECEIVE_LIMIT;
        RECEIVE(&mut u, late).unwrap();
        assert_eq!(u.0.attempt, 2);
        RECEIVED(&mut u, late).unwrap();
        assert_eq!(u.0.expires_at, late + STORED_FOR);
        let e = USE(&mut u, late + STORED_FOR).unwrap_err().error;
        assert!(e.is(Kind::NotFound), "expired file: {e}");
    }

    #[test]
    fn checks_the_file() {
        for (name, size, sum_) in [
            ("size", 6, sum()),
            ("sum", 5, "ab".repeat(32)),
            ("empty", 0, sum()),
        ] {
            let mut u = new("a.pdf", "", 5, &sum()).unwrap();
            RECEIVE(&mut u, NOW).unwrap();
            let e = u
                .received(&Incoming::default(), size, sum_, &LIMITS, NOW)
                .unwrap_err();
            assert!(e.error.is(Kind::Invalid), "{name}");
            assert_eq!(u.0.state, UploadState::Receiving, "{name}");
        }
        // What a person picks brings its own name; add_attachment may change
        // it.
        let mut u = new("a.pdf", "", 0, "").unwrap();
        RECEIVE(&mut u, NOW).unwrap();
        let picked = Incoming {
            size: None,
            name: "IMG_1.jpg".into(),
            content_type: "image/jpeg".into(),
        };
        u.received(&picked, 5, sum(), &LIMITS, NOW).unwrap();
        // A refused name must not use the upload up.
        let e = u.take(Uuid::nil(), "../x", NOW).unwrap_err();
        assert!(e.is(Kind::Invalid) && u.0.state == UploadState::Stored);
        let (f, _) = u.take(Uuid::nil(), "Foto.jpg", NOW).unwrap();
        assert_eq!(
            (f.name.as_str(), f.content_type.as_str()),
            ("Foto.jpg", "image/jpeg")
        );
        assert_eq!((f.size, f.sha256), (5, sum()));
    }

    #[test]
    fn new_uploads() {
        let refused = |u: Result<Upload>| {
            let e = u.map(|_| ()).unwrap_err();
            assert!(e.is(Kind::Invalid), "{e}");
            e.to_string()
        };
        refused(new("../x", "", 0, ""));
        refused(new("a", "", 0, "abc"));
        refused(new("a", "", 0, &"z".repeat(64)));
        refused(new("a", "", -1, ""));
        let words = refused(new("a", "", LIMITS.file + 1, ""));
        assert!(words.contains("15 MB (15728640 bytes)"), "{words}");
        let u = new("a.pdf", "", LIMITS.file, &"AB".repeat(32)).unwrap();
        assert_eq!(u.0.want_sha256, "ab".repeat(32));
    }
}
