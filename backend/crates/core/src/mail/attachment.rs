//! Files on a draft.

use sha2::{Digest, Sha256};

use crate::kernel::{Kind, Result, Time, Uuid, refusal};

use super::mime::{parse_media_type, type_by_ending};
use super::{Draft, DraftState, Limits, Mailbox};

const MAX_COUNT: usize = 20;
const MAX_FILE_NAME: usize = 200;

/// Describes a file on a draft; the bytes are kept apart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttachmentInfo {
    pub id: Uuid,
    pub name: String,
    pub content_type: String,
    pub size: i64,
    /// In hex; empty for files attached before mailgate kept it.
    pub sha256: String,
    /// Too large for a mail; the mail has a link to it (`SharedFile`).
    pub link: bool,
}

/// A file with its bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttachmentFile {
    pub info: AttachmentInfo,
    pub data: Vec<u8>,
}

/// Writes a hash in hex.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// Characters that break a header or disguise a name: control characters, and
/// those that turn the reading direction ("gnp.exe" that reads "exe.png").
fn unsafe_in_name(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn needs_a_name() -> crate::kernel::Error {
    refusal(Kind::Invalid, "the attachment needs a file name")
}

fn too_long() -> crate::kernel::Error {
    refusal(
        Kind::Invalid,
        format!("the file name may have at most {MAX_FILE_NAME} characters"),
    )
}

/// Takes a plain file name as it is or refuses it.
pub fn file_name(name: &str) -> Result<String> {
    if matches!(name, "" | "." | "..") {
        return Err(needs_a_name());
    }
    if name.contains(['/', '\\']) || name.contains(unsafe_in_name) {
        return Err(refusal(
            Kind::Invalid,
            "the file name must be a plain name such as invoice.pdf: no path, no control characters",
        ));
    }
    if name.chars().count() > MAX_FILE_NAME {
        return Err(too_long());
    }
    Ok(name.to_owned())
}

/// A valid content type: the given one, or the one the name suggests.
pub(super) fn file_type(name: &str, content_type: &str) -> String {
    let given = content_type.trim().to_lowercase();
    match parse_media_type(&given) {
        Some((kind, _)) if kind.contains('/') => given,
        _ => type_by_ending(name)
            .unwrap_or("application/octet-stream")
            .to_owned(),
    }
}

impl AttachmentFile {
    /// Checks a file before it goes on a draft. Names come from received mail
    /// too, so what does not belong into one is taken out. `max` is the most
    /// bytes on this way ([`Limits`]).
    pub fn new(
        id: Uuid,
        name: &str,
        content_type: &str,
        data: Vec<u8>,
        max: i64,
    ) -> Result<AttachmentFile> {
        let invalid = |msg: String| Err(refusal(Kind::Invalid, msg));
        let name = name.replace('\\', "/");
        let name = name.trim_end_matches('/');
        let name = name.rsplit('/').next().unwrap_or_default().trim();
        let name: String = name
            .chars()
            .filter(|c| !unsafe_in_name(*c) && *c != '"')
            .collect();
        if name.is_empty() || name == "." {
            return Err(needs_a_name());
        }
        if name.chars().count() > MAX_FILE_NAME {
            return Err(too_long());
        }
        if data.is_empty() {
            return invalid(format!("the attachment {name:?} is empty"));
        }
        if data.len() as i64 > max {
            return invalid(format!(
                "the attachment {name:?} is larger than {} MB",
                max >> 20
            ));
        }
        Ok(AttachmentFile {
            info: AttachmentInfo {
                id,
                content_type: file_type(&name, content_type),
                name,
                size: data.len() as i64,
                sha256: hex(&Sha256::digest(&data)),
                link: false,
            },
            data,
        })
    }
}

impl Draft {
    fn may_change_files(&self) -> Result<()> {
        match self.0.state {
            DraftState::Sending | DraftState::Sent => Err(self.no_longer()),
            _ => Ok(()),
        }
    }

    /// Adds a file. Like any change, it takes a waiting draft back: the owner
    /// approves exactly what is sent, files included.
    pub fn attach(&mut self, m: &Mailbox, f: AttachmentInfo, l: &Limits, now: Time) -> Result<()> {
        m.may_draft()?;
        self.may_change_files()?;
        let invalid = |msg: String| Err(refusal(Kind::Invalid, msg));
        let files = &mut self.0.attachments;
        if files.len() >= MAX_COUNT {
            return invalid(format!("a draft may have at most {MAX_COUNT} attachments"));
        }
        // Files behind links do not make the mail larger.
        let total: i64 = files.iter().filter(|a| !a.link).map(|a| a.size).sum();
        if !f.link && total + f.size > l.draft() {
            return invalid(format!(
                "the attachments of a draft may have at most {} MB together",
                l.draft() >> 20
            ));
        }
        files.push(f);
        self.changed(now);
        Ok(())
    }

    /// Removes a file.
    pub fn detach(&mut self, m: &Mailbox, id: Uuid, now: Time) -> Result<()> {
        m.may_draft()?;
        self.may_change_files()?;
        let files = &mut self.0.attachments;
        let Some(i) = files.iter().position(|a| a.id == id) else {
            return Err(refusal(
                Kind::NotFound,
                format!("the draft has no attachment {id}"),
            ));
        };
        files.remove(i);
        self.changed(now);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Received mail may bring disguised names; they are cleaned, not refused.
    #[test]
    fn cleaned_names() {
        let new = |name: &str| {
            let f = AttachmentFile::new(Uuid::nil(), name, "", b"abc".to_vec(), 1 << 20);
            f.map(|f| f.info)
        };
        let f = new("C:\\x\\gnp\u{202e}\".exe").unwrap();
        assert_eq!(f.name, "gnp.exe");
        assert_eq!(
            f.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let f = new("C:\\Users\\x\\Rechnung \"Dez\".pdf").unwrap();
        assert_eq!(
            (f.name.as_str(), f.content_type.as_str()),
            ("Rechnung Dez.pdf", "application/pdf")
        );
        for bad in ["", "/", "."] {
            assert!(new(bad).unwrap_err().is(Kind::Invalid), "{bad:?}");
        }
    }

    #[test]
    fn plain_names_and_types() {
        let long = "a".repeat(201);
        for bad in [
            "",
            ".",
            "..",
            "../x",
            "a\\b",
            "a\r\nBcc: x",
            "gnp\u{202e}fdp.exe",
            &long,
        ] {
            assert!(file_name(bad).unwrap_err().is(Kind::Invalid), "{bad:?}");
        }
        for (name, given, want) in [
            ("Übersicht (2026).pdf", "", "application/pdf"),
            ("a.pdf", "nonsense", "application/pdf"),
            ("a.unknownext", "", "application/octet-stream"),
            ("a.zip", "application/zip", "application/zip"),
            (
                "a.bin",
                "application/zip\r\nBcc: x",
                "application/octet-stream",
            ),
        ] {
            assert_eq!(file_name(name).unwrap(), name);
            assert_eq!(file_type(name, given), want, "{name} {given:?}");
        }
    }
}
