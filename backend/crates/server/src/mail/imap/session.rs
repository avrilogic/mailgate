//! What mailgate needs of IMAP (RFC 3501): one command at a time, and answers
//! read into values. It is not async-imap because that sends no literals in a
//! search, which a text with an umlaut needs, and leaves the names of folders
//! in UTF-7.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::io;
use std::time::Duration;

use mailgate_core::kernel::{Error, Kind, fault, refusal};
use tokio::time::timeout;

use super::value::{Row, Value, to_utf7, values};
use crate::mail::wire::{Wire, broken};

const GOODBYE: Duration = Duration::from_secs(5);
/// The most one command may bring: the largest attachment and much more.
const MAX_ANSWER: usize = 256 << 20;
const MAX_QUOTED: usize = 1000;

pub struct Session {
    wire: Wire,
    count: u32,
    /// How many bytes the server may still send for this command.
    left: usize,
    capabilities: Vec<String>,
}

pub type Answer = std::result::Result<Vec<Row>, Failed>;

pub enum Failed {
    /// The server said no, in these words.
    Refused(String),
    Broken(io::Error),
}

impl From<io::Error> for Failed {
    fn from(e: io::Error) -> Self {
        Failed::Broken(e)
    }
}

impl Failed {
    pub fn words(&self) -> String {
        match self {
            Failed::Refused(text) => text.clone(),
            Failed::Broken(e) => e.to_string(),
        }
    }

    /// For the owner, if the server refused; otherwise for the log.
    pub fn during(self, what: &str) -> Error {
        match self {
            Failed::Refused(text) => refusal(
                Kind::Precondition,
                format!("{what}: the server says {text:?}"),
            ),
            Failed::Broken(e) => fault(format!("{what}: {e}")),
        }
    }
}

enum Response {
    /// The server waits for the rest of a command.
    More,
    Status(Status),
    Data(Row),
}

/// How a command ended; with the tag "*" a remark of the server.
struct Status {
    tag: String,
    /// OK, NO, BAD, BYE or PREAUTH.
    word: String,
    code: Row,
    text: String,
}

impl Session {
    pub fn new(wire: Wire) -> Self {
        Self {
            wire,
            count: 0,
            left: MAX_ANSWER,
            capabilities: Vec::new(),
        }
    }

    pub fn into_wire(self) -> Wire {
        self.wire
    }

    pub async fn greeting(&mut self) -> std::result::Result<(), Failed> {
        match self.response().await? {
            Response::Status(s) if s.word == "BYE" => Err(Failed::Refused(s.text)),
            Response::Status(_) => Ok(()),
            _ => Err(broken("this is not IMAP").into()),
        }
    }

    pub async fn login(&mut self, user: &str, password: &str) -> std::result::Result<(), Failed> {
        let login = Command::new("LOGIN").text(user).text(password);
        let mut rows = self.run(login).await?;
        if !rows.iter().any(|row| row[0].is("CAPABILITY")) {
            rows = self.run(Command::new("CAPABILITY")).await?;
        }
        let told = rows.iter().filter(|row| row[0].is("CAPABILITY"));
        self.capabilities = told.flatten().map(Value::text).collect();
        Ok(())
    }

    /// Whether the server has a capability.
    pub fn can(&self, what: &str) -> bool {
        self.capabilities
            .iter()
            .any(|c| c.eq_ignore_ascii_case(what))
    }

    /// Says goodbye. Whatever the server says to that, the work is done.
    pub async fn logout(mut self) {
        let _ = timeout(GOODBYE, self.run(Command::new("LOGOUT"))).await;
    }

    /// Runs one command and returns what the server told meanwhile.
    pub async fn run(&mut self, command: Command<'_>) -> Answer {
        self.count += 1;
        self.left = MAX_ANSWER;
        let tag = format!("A{}", self.count);
        let mut rows = Vec::new();
        for (at, piece) in command.pieces(&tag).iter().enumerate() {
            // Every second piece is a literal, which the server must ask for.
            if at % 2 == 1 {
                self.read(&tag, true, &mut rows).await?;
            }
            self.wire.allow(piece.len());
            self.wire.write(piece).await?;
        }
        self.read(&tag, false, &mut rows).await?;
        rows.retain(|row| !row.is_empty());
        Ok(rows)
    }

    /// Reads until the server asks for a literal, or until the command is done.
    async fn read(
        &mut self,
        tag: &str,
        literal: bool,
        rows: &mut Vec<Row>,
    ) -> std::result::Result<(), Failed> {
        loop {
            match self.response().await? {
                Response::More if literal => return Ok(()),
                Response::More => {}
                Response::Data(row) => rows.push(row),
                Response::Status(s) if s.tag == tag && s.word != "OK" => {
                    return Err(Failed::Refused(s.text));
                }
                Response::Status(s) => {
                    rows.push(s.code);
                    if s.tag == tag {
                        return Ok(());
                    }
                }
            }
        }
    }

    async fn response(&mut self) -> io::Result<Response> {
        self.wire.allow(0);
        let mut line = self.line().await?;
        let text = String::from_utf8_lossy(&line);
        let (tag, rest) = text.split_once(' ').unwrap_or((&text, ""));
        if tag == "+" {
            return Ok(Response::More);
        }
        let (word, rest) = rest.split_once(' ').unwrap_or((rest, ""));
        let word = word.to_ascii_uppercase();
        if ["OK", "NO", "BAD", "BYE", "PREAUTH"].contains(&word.as_str()) {
            let code = rest.strip_prefix('[').and_then(|r| r.split_once(']'));
            let (code, text) = code.unwrap_or(("", rest));
            return Ok(Response::Status(Status {
                tag: tag.to_owned(),
                word,
                code: values(code.as_bytes(), VecDeque::new()),
                text: text.trim().to_owned(),
            }));
        }
        let (mut literals, mut next) = (VecDeque::new(), literal(&line));
        while let Some(size) = next {
            self.left = self.left.checked_sub(size).ok_or_else(too_much)?;
            self.wire.allow(size);
            literals.push_back(self.wire.bytes(size).await?);
            let more = self.line().await?;
            next = literal(&more);
            line.extend(more);
        }
        let mut row = values(&line, literals);
        row.drain(..1.min(row.len())); // the star
        Ok(Response::Data(row))
    }

    async fn line(&mut self) -> io::Result<Vec<u8>> {
        let line = self.wire.line(self.left).await?;
        self.left = self.left.checked_sub(line.len() + 2).ok_or_else(too_much)?;
        Ok(line)
    }
}

fn too_much() -> io::Error {
    broken("the server sends too much")
}

/// A command in pieces: text, and between two texts a literal.
pub struct Command<'a>(Vec<Cow<'a, [u8]>>);

impl<'a> Command<'a> {
    pub fn new(words: impl Into<String>) -> Self {
        Command(vec![Cow::Owned(words.into().into_bytes())])
    }

    pub fn word(mut self, word: &str) -> Self {
        self.push(&format!(" {word}"));
        self
    }

    /// Adds a text from outside, which must not become part of the command.
    pub fn text(mut self, text: &str) -> Self {
        let plain = text.len() <= MAX_QUOTED && text.chars().all(|c| matches!(c, ' '..='~'));
        if !plain {
            return self.literal(text.as_bytes().to_vec());
        }
        let text = text.replace('\\', r"\\").replace('"', r#"\""#);
        self.push(&format!(" \"{text}\""));
        self
    }

    pub fn folder(self, name: &str) -> Self {
        self.text(&to_utf7(name))
    }

    /// Adds bytes as they are.
    pub fn literal(mut self, bytes: impl Into<Cow<'a, [u8]>>) -> Self {
        let bytes = bytes.into();
        self.push(&format!(" {{{}}}\r\n", bytes.len()));
        self.0.extend([bytes, Cow::Owned(Vec::new())]);
        self
    }

    /// The last piece is always a text.
    fn push(&mut self, text: &str) {
        if let Some(last) = self.0.last_mut() {
            last.to_mut().extend(text.as_bytes());
        }
    }

    fn pieces(mut self, tag: &str) -> Vec<Cow<'a, [u8]>> {
        self.push("\r\n");
        self.0[0]
            .to_mut()
            .splice(..0, format!("{tag} ").into_bytes());
        self.0
    }
}

/// The size of the literal a line announces at its end: "{12}".
fn literal(line: &[u8]) -> Option<usize> {
    let inner = line.strip_suffix(b"}")?;
    let start = inner.iter().rposition(|b| *b == b'{')?;
    let size = std::str::from_utf8(&inner[start + 1..]).ok()?;
    size.trim_end_matches('+').parse().ok()
}
