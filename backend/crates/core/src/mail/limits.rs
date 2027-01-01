//! How large files may be.

use std::fmt;

use crate::kernel::{Error, Kind, Result, refusal};

use super::size;

/// The largest file that travels inside a tool call, in base64 and through the
/// model. Larger ones go with an upload.
pub const MAX_INLINE: i64 = 15 << 20;
/// What all files of a draft may have together, even if one file alone may have
/// less.
const MIN_DRAFT_TOTAL: i64 = 20 << 20;

/// The operator sets them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// The largest single file inside a mail, in bytes.
    pub file: i64,
    /// The largest file that goes out as a link, because it is larger than
    /// `file`; 0 if none does.
    pub link: i64,
    /// What all files behind links may take together.
    pub space: i64,
    /// How long such a file is there.
    pub keep_days: i32,
    /// How long after somebody downloaded it.
    pub keep_after_days: i32,
}

impl Limits {
    /// The largest file a draft takes, one way or the other.
    pub fn largest(&self) -> i64 {
        self.file.max(self.link)
    }

    /// Whether a file goes out as a link.
    pub(super) fn as_link(&self, size: i64) -> bool {
        size > self.file && size <= self.link
    }

    /// The most for all files of one draft together.
    pub fn draft(&self) -> i64 {
        self.file.max(MIN_DRAFT_TOTAL)
    }

    /// The largest file a tool call may carry onto a draft.
    pub fn inline(&self) -> i64 {
        self.file.min(MAX_INLINE)
    }

    pub(super) fn check(&self, size: i64) -> std::result::Result<(), TooLarge> {
        match size > self.largest() {
            true => Err(TooLarge {
                limit: self.largest(),
                unsized_: false,
            }),
            false => Ok(()),
        }
    }
}

/// Refuses a file over the limit. It has a type of its own because HTTP has a
/// status of its own for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLarge {
    pub limit: i64,
    /// A larger file would do if its size were known before it is sent.
    pub unsized_: bool,
}

impl fmt::Display for TooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (limit, words) = (self.limit, size(self.limit));
        match self.unsized_ {
            true => write!(
                f,
                "the file is larger than {words}, the most mailgate takes without knowing the size first; send it with a Content-Length"
            ),
            false => write!(
                f,
                "the file is larger than {words} ({limit} bytes), the most mailgate takes"
            ),
        }
    }
}

impl From<TooLarge> for Error {
    fn from(e: TooLarge) -> Error {
        refusal(Kind::Invalid, e.to_string())
    }
}

/// Refuses a message of `size` bytes that is larger than the most its mail
/// server takes; `most` is 0 if the server names no limit.
pub fn fits_server(size: usize, most: i64) -> Result<()> {
    if most <= 0 || size as i64 <= most {
        return Ok(());
    }
    let mb = |n: f64| n / f64::from(1 << 20);
    Err(refusal(
        Kind::Precondition,
        format!(
            "the message has {:.1} MB, but the mail server takes at most {:.1} MB; attachments grow by a third inside a message, so remove one or make it smaller",
            mb(size as f64),
            mb(most as f64)
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits() {
        const MB: i64 = 1 << 20;
        // File, one draft, inside a tool call.
        for (file, draft, inline) in [(5, 20, 5), (15, 20, 15), (20, 20, 15), (40, 40, 15)] {
            let l = Limits {
                file: file * MB,
                ..Default::default()
            };
            assert_eq!(
                (l.draft(), l.inline()),
                (draft * MB, inline * MB),
                "{file} MB"
            );
        }
        assert!(fits_server(5, 0).is_ok() && fits_server(5, 5).is_ok());
        let e = fits_server(27 << 20, 25 << 20).unwrap_err();
        assert!(e.is(Kind::Precondition));
        let words = e.to_string();
        assert!(
            words.contains("27.0 MB") && words.contains("25.0 MB"),
            "{words}"
        );
    }
}
