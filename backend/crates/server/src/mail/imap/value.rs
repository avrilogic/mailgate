//! The values in the answers of an IMAP server, and the names of its folders.

use std::collections::VecDeque;
use std::mem;

use base64::Engine;
use base64::alphabet::IMAP_MUTF7;
use base64::engine::general_purpose::{GeneralPurpose, NO_PAD};

use super::text::utf8;

const MAX_DEPTH: usize = 100;
const UTF7: GeneralPurpose = GeneralPurpose::new(&IMAP_MUTF7, NO_PAD);

/// The values of one answer: of `* LIST (\Sent) "/" Sent` those after the star,
/// of `OK [UIDVALIDITY 7] fine` those in the brackets.
pub type Row = Vec<Value>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Nil,
    /// An atom, a number, a quoted text or a literal.
    Word(Vec<u8>),
    List(Vec<Value>),
}

impl Value {
    pub fn bytes(&self) -> &[u8] {
        match self {
            Value::Word(bytes) => bytes,
            _ => b"",
        }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        match self {
            Value::Word(bytes) => bytes,
            _ => Vec::new(),
        }
    }

    pub fn text(&self) -> String {
        utf8(self.bytes())
    }

    pub fn is(&self, word: &str) -> bool {
        self.bytes().eq_ignore_ascii_case(word.as_bytes())
    }

    /// 0 if it is none.
    pub fn number(&self) -> u32 {
        self.text().parse().unwrap_or(0)
    }

    /// Empty if it is none.
    pub fn list(&self) -> &[Value] {
        match self {
            Value::List(list) => list,
            _ => &[],
        }
    }
}

/// Reads a line; `{12}` in it stands for the next of the literals. What breaks
/// the grammar is read as well as it goes.
pub fn values(line: &[u8], mut literals: VecDeque<Vec<u8>>) -> Row {
    let (mut outer, mut list) = (Vec::<Row>::new(), Row::new());
    let close = |list: &mut Row, before: Row| {
        let inner = mem::replace(list, before);
        list.push(Value::List(inner));
    };
    let mut rest = line;
    while let Some(first) = rest.first() {
        let length = match first {
            b' ' => 1,
            b'(' => {
                if outer.len() < MAX_DEPTH {
                    outer.push(mem::take(&mut list));
                }
                1
            }
            b')' => {
                if let Some(before) = outer.pop() {
                    close(&mut list, before);
                }
                1
            }
            b'"' => {
                let (text, length) = quoted(rest);
                list.push(Value::Word(text));
                length
            }
            b'{' if let Some(literal) = literals.pop_front() => {
                list.push(Value::Word(literal));
                rest.iter().take_while(|b| **b != b'}').count() + 1
            }
            _ => {
                let atom = &rest[..atom_length(rest)];
                list.push(match atom.eq_ignore_ascii_case(b"NIL") {
                    true => Value::Nil,
                    false => Value::Word(atom.to_vec()),
                });
                atom.len()
            }
        };
        rest = &rest[length..];
    }
    while let Some(before) = outer.pop() {
        close(&mut list, before);
    }
    list
}

/// Reads a text from its first quote on, and tells how long it is with quotes.
fn quoted(s: &[u8]) -> (Vec<u8>, usize) {
    let (mut text, mut escaped) = (Vec::new(), false);
    for (at, b) in s.iter().enumerate().skip(1) {
        match b {
            _ if escaped => {
                text.push(*b);
                escaped = false;
            }
            b'\\' => escaped = true,
            b'"' => return (text, at + 1),
            _ => text.push(*b),
        }
    }
    (text, s.len())
}

/// An atom goes up to a space or a parenthesis, except for those between the
/// brackets of "BODY[HEADER.FIELDS (References)]".
fn atom_length(s: &[u8]) -> usize {
    let body = s.len() > 5 && s[..5].eq_ignore_ascii_case(b"BODY[");
    let inside = match body {
        true => s.iter().position(|b| *b == b']').unwrap_or(0),
        false => 0,
    };
    let after = s[inside..].iter().take_while(|b| !b" ()".contains(b));
    inside + after.count()
}

/// Writes the name of a folder in the UTF-7 of IMAP (RFC 3501, 5.1.3).
pub fn to_utf7(name: &str) -> String {
    let plain = |c: &char| matches!(c, ' '..='~');
    let chars: Vec<char> = name.chars().collect();
    let runs = chars.chunk_by(|a, b| plain(a) == plain(b)).map(|run| {
        let run: String = run.iter().collect();
        if run.starts_with(|c| plain(&c)) {
            return run.replace('&', "&-");
        }
        let units: Vec<u8> = run.encode_utf16().flat_map(u16::to_be_bytes).collect();
        format!("&{}-", UTF7.encode(units))
    });
    runs.collect()
}

/// The way back. A name that is no UTF-7 stays as it is.
pub fn from_utf7(raw: &[u8]) -> String {
    let name = utf8(raw);
    decoded(&name).unwrap_or(name)
}

fn decoded(name: &str) -> Option<String> {
    let (mut out, mut rest) = (String::new(), name);
    while let Some((before, coded)) = rest.split_once('&') {
        let (coded, after) = coded.split_once('-')?;
        out.push_str(before);
        if coded.is_empty() {
            out.push('&');
        }
        let bytes = UTF7.decode(coded).ok()?;
        let (units, left) = bytes.as_chunks();
        let units: Vec<u16> = units.iter().map(|u| u16::from_be_bytes(*u)).collect();
        out.push_str(
            &String::from_utf16(&units)
                .ok()
                .filter(|_| left.is_empty())?,
        );
        rest = after;
    }
    Some(out + rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        let word = |s: &str| Value::Word(s.into());
        let line = br#"* 1 FETCH (UID 7 BODY[HEADER.FIELDS ("To")]<0> {3} X "a\"b (" NIL ()"#;
        let row = values(line, VecDeque::from([b"a)\r".to_vec()]));
        let fetched = Value::List(vec![
            word("UID"),
            word("7"),
            word(r#"BODY[HEADER.FIELDS ("To")]<0>"#),
            word("a)\r"),
            word("X"),
            word("a\"b ("),
            Value::Nil,
            Value::List(vec![]),
        ]);
        assert_eq!(row, [word("*"), word("1"), word("FETCH"), fetched]);
        values("(".repeat(100_000).as_bytes(), VecDeque::new());
        values(b") \"open \\", VecDeque::new());
    }

    #[test]
    fn folder_names() {
        for (name, coded) in [
            ("Entwürfe", "Entw&APw-rfe"),
            ("A & B", "A &- B"),
            ("日本語/😀", "&ZeVnLIqe-/&2D3eAA-"),
        ] {
            assert_eq!(to_utf7(name), coded);
            assert_eq!(from_utf7(coded.as_bytes()), name);
        }
        for odd in ["A & B", "&x-", "Entwürfe"] {
            assert_eq!(from_utf7(odd.as_bytes()), odd);
        }
    }
}
