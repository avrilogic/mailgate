//! Turns what a mail carries into plain text: transfer encodings, character
//! sets, encoded words in headers, and HTML.

use base64::Engine;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use mail_parser::decoders::charsets::Charset;
use mail_parser::decoders::html::add_html_token;

const SNIPPET: usize = 200;

/// Undoes the transfer encoding as far as it goes, and tells whether it went
/// to the end.
pub fn undo(raw: Vec<u8>, encoding: &str) -> (Vec<u8>, bool) {
    match encoding {
        "base64" => base64(&raw),
        "quoted-printable" => quoted_printable(&raw),
        _ => (raw, true),
    }
}

/// Decodes a text part. It may be cut anywhere or have mistakes: what decodes
/// until there is better than nothing.
pub fn decode(raw: Vec<u8>, encoding: &str, charset: &str) -> String {
    let (bytes, _) = undo(raw, encoding);
    from_charset(charset, &bytes).unwrap_or_else(|| utf8(&bytes))
}

/// None if nobody knows the character set.
pub fn from_charset(label: &str, bytes: &[u8]) -> Option<String> {
    if ["", "utf-8", "us-ascii"].contains(&label.to_ascii_lowercase().as_str()) {
        return Some(utf8(bytes));
    }
    let charset = Charset::from_label(label.as_bytes())?;
    Some(charset.decode(bytes).into_owned())
}

/// Every run of bytes that are no UTF-8 becomes one U+FFFD.
pub fn utf8(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut gap = false;
    for chunk in bytes.utf8_chunks() {
        if gap && !chunk.valid().is_empty() {
            out.push('\u{fffd}');
            gap = false;
        }
        out.push_str(chunk.valid());
        gap |= !chunk.invalid().is_empty();
    }
    if gap {
        out.push('\u{fffd}');
    }
    out
}

fn base64(raw: &[u8]) -> (Vec<u8>, bool) {
    const LENIENT: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(DecodePaddingMode::RequireCanonical),
    );
    let mut text = raw.to_vec();
    text.retain(|b| !b" \t\r\n".contains(b));
    let all = text.len();
    let padding = text.iter().position(|b| *b == b'=').unwrap_or(all);
    text.truncate(padding.next_multiple_of(4).min(all / 4 * 4));
    match LENIENT.decode(&text) {
        Ok(data) => (data, text.len() == all),
        Err(e) => {
            let good = match e {
                base64::DecodeError::InvalidByte(at, _) => at / 4 * 4,
                _ => text.len().saturating_sub(4),
            };
            (LENIENT.decode(&text[..good]).unwrap_or_default(), false)
        }
    }
}

/// Reads like most mail programs: an "=" that begins no escape stands for
/// itself, and white space at the end of a line is not part of the text.
fn quoted_printable(raw: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::with_capacity(raw.len());
    for whole in raw.split_inclusive(|b| *b == b'\n') {
        let line = whole.trim_ascii_end();
        let (line, end) = match line.strip_suffix(b"=") {
            Some(line) => (line, &b""[..]),
            None if whole.ends_with(b"\r\n") => (line, &b"\r\n"[..]),
            None if whole.ends_with(b"\n") => (line, &b"\n"[..]),
            None => (line, &b""[..]),
        };
        let mut rest = line;
        while let [b, after @ ..] = rest {
            rest = after;
            match b {
                b'=' if let Some(byte) = hex(after) => {
                    out.push(byte);
                    rest = &after[2..];
                }
                b'\t' | b'\r' | b' '..=b'~' | 0x80.. => out.push(*b),
                _ => return (out, false),
            }
        }
        out.extend(end);
    }
    (out, true)
}

/// Undoes escapes of two hex digits after a sign, such as "%C3".
pub fn unescape(text: &[u8], sign: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text;
    while let [b, after @ ..] = rest {
        let escaped = hex(after).filter(|_| *b == sign);
        out.push(escaped.unwrap_or(*b));
        rest = if escaped.is_some() {
            &after[2..]
        } else {
            after
        };
    }
    out
}

fn hex(text: &[u8]) -> Option<u8> {
    let digit = |at: usize| char::from(*text.get(at)?).to_digit(16);
    Some((digit(0)? * 16 + digit(1)?) as u8)
}

/// Decodes the words of a header like "=?utf-8?Q?Gr=C3=BC=C3=9Fe?=" (RFC
/// 2047). A broken word stays as it is; with an unknown character set all does.
pub fn header(raw: &[u8]) -> String {
    let raw = utf8(raw);
    words(&raw).unwrap_or(raw)
}

fn words(raw: &str) -> Option<String> {
    let mut out = String::new();
    let (mut rest, mut after_word) = (raw, false);
    while let Some(start) = rest.find("=?") {
        let (before, word) = rest.split_at(start);
        let Some((charset, text, after)) = split_word(&word[2..]) else {
            out.push_str(before);
            out.push_str("=?");
            (rest, after_word) = (&word[2..], false);
            continue;
        };
        // The space between two words only separates them.
        if !after_word || !before.trim_ascii().is_empty() {
            out.push_str(before);
        }
        out.push_str(&from_charset(charset, &text)?);
        (rest, after_word) = (after, true);
    }
    out.push_str(rest);
    Some(out)
}

/// Splits "charset?Q?text?= after" and decodes the text.
fn split_word(s: &str) -> Option<(&str, Vec<u8>, &str)> {
    let (charset, s) = s.split_once('?')?;
    let (encoding, s) = s.split_once('?')?;
    let (text, after) = s.split_once("?=")?;
    let text = match encoding {
        "B" | "b" => match base64(text.as_bytes()) {
            (text, true) => text,
            _ => return None,
        },
        "Q" | "q" => unescape(text.replace('_', " ").as_bytes(), b'='),
        _ => return None,
    };
    Some((charset, text, after))
}

/// The beginning of a text in one line.
pub fn snippet(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let line = words.join(" ");
    match line.char_indices().nth(SNIPPET) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

const BLOCKS: &[&str] = &[
    "p",
    "div",
    "br",
    "tr",
    "li",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "table",
    "blockquote",
    "pre",
    "hr",
    "section",
    "article",
    "header",
    "footer",
    "ul",
    "ol",
];
const HIDDEN: &[&str] = &["script", "style", "head", "title"];
/// What is in these is text, whatever it looks like.
const RAW: &[&str] = &[
    "iframe",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
    "script",
    "style",
    "textarea",
    "title",
    "xmp",
];
const SPACE: [char; 5] = [' ', '\t', '\r', '\n', '\x0c'];

/// Turns an HTML mail into plain text for an agent: no scripts or styles, a
/// line break for every block, links as "text <url>".
pub fn from_html(src: &str) -> String {
    let src = src.replace("\r\n", "\n").replace('\r', "\n");
    let (mut out, mut hidden, mut href) = (String::new(), 0, String::new());
    let mut rest = &src[..];
    while let Some(start) = next_tag(rest) {
        if hidden == 0 {
            out.push_str(&entities(&rest[..start], false));
        }
        let tag = &rest[start + 1..];
        let closing = tag.starts_with('/');
        let inner = tag.strip_prefix('/').unwrap_or(tag);
        if !inner.starts_with(|c: char| c.is_ascii_alphabetic()) {
            rest = after_comment(tag);
            continue;
        }
        let Some((name, attributes, after)) = read_tag(inner) else {
            return tidy(&out); // the mail ends inside of a tag
        };
        rest = after;
        let name = name.as_str();
        let value = |key: &str| {
            let found = attributes.iter().find(|(k, _)| k == key);
            found.map_or(String::new(), |(_, v)| entities(v, true))
        };
        let block = BLOCKS.contains(&name) && hidden == 0;
        if closing {
            if HIDDEN.contains(&name) {
                hidden -= i32::from(hidden > 0);
            } else if name == "a" && !href.is_empty() && hidden == 0 {
                out.push_str(&format!(" <{href}>"));
                href.clear();
            } else if block {
                out.push('\n');
            }
            continue;
        }
        match name {
            _ if HIDDEN.contains(&name) => hidden += 1,
            "a" => {
                href = value("href");
                if !href.starts_with("http") {
                    href.clear();
                }
            }
            "img" if hidden == 0 && !value("alt").is_empty() => {
                out.push_str(&format!("[{}]", value("alt")));
            }
            "li" if block => out.push_str("\n- "),
            _ if block => out.push('\n'),
            _ => {}
        }
        if RAW.contains(&name) {
            let (text, after) = rest.split_at(raw_end(rest, name));
            rest = after;
            match name {
                _ if hidden > 0 => {}
                "textarea" => out.push_str(&entities(text, false)),
                _ => out.push_str(text),
            }
        }
    }
    if hidden == 0 {
        out.push_str(&entities(rest, false));
    }
    tidy(&out)
}

/// Finds the next "<" that begins a tag or a comment.
fn next_tag(s: &str) -> Option<usize> {
    let mut found = s.match_indices('<').map(|(at, _)| at);
    found.find(|at| match s.as_bytes()[at + 1..] {
        [b'/', _, ..] | [b'!' | b'?', ..] => true,
        [c, ..] => c.is_ascii_alphabetic(),
        [] => false,
    })
}

/// Skips "!--a comment-->", "!DOCTYPE html>" and the like.
fn after_comment(s: &str) -> &str {
    let mut ends = s.match_indices('>');
    let end = match s.strip_prefix("!--") {
        // "<!-->" is a whole comment.
        Some(_) => ends.find(|(at, _)| {
            let text = &s[1..*at];
            text.ends_with("--") || text.len() > 2 && text.ends_with("--!")
        }),
        None => ends.next(),
    };
    end.map_or("", |(at, _)| &s[at + 1..])
}

type Attributes<'a> = Vec<(String, &'a str)>;

/// Reads a tag from its name on: the name and the keys in small letters, and
/// what comes after the tag. None if the text ends before the tag does.
fn read_tag(s: &str) -> Option<(String, Attributes<'_>, &str)> {
    let (name, mut s) = s.split_at(s.find(|c| SPACE.contains(&c) || "/>".contains(c))?);
    let mut attributes = Vec::new();
    loop {
        s = s.trim_start_matches(SPACE);
        if let Some(after) = s.strip_prefix('>') {
            return Some((name.to_ascii_lowercase(), attributes, after));
        }
        // An "=" at the beginning belongs to the key.
        let ends =
            |&(at, c): &(usize, char)| SPACE.contains(&c) || "/>".contains(c) || c == '=' && at > 0;
        let (key, after) = s.split_at(s.char_indices().find(ends)?.0);
        s = after.trim_start_matches(SPACE);
        let mut value = "";
        if let Some(after) = s.strip_prefix('/') {
            s = after;
        } else if let Some(after) = s.strip_prefix('=') {
            s = after.trim_start_matches(SPACE);
            (value, s) = match s.chars().next()? {
                quote @ ('"' | '\'') => s[1..].split_once(quote)?,
                _ => s.split_at(s.find(|c| SPACE.contains(&c) || c == '>')?),
            };
        }
        if !key.is_empty() {
            attributes.push((key.to_ascii_lowercase(), value));
        }
    }
}

/// Where the raw text of an element ends; "plaintext" never does.
fn raw_end(s: &str, name: &str) -> usize {
    let mut ends = s.match_indices("</").map(|(at, _)| at);
    let end = ends.find(|at| {
        let after = &s.as_bytes()[at + 2..];
        name != "plaintext"
            && after.len() > name.len()
            && after[..name.len()].eq_ignore_ascii_case(name.as_bytes())
            && b" \t\r\n\x0c/>".contains(&after[name.len()])
    });
    end.unwrap_or(s.len())
}

/// The entities that need no semicolon.
const OLD: &str = "AElig AMP Aacute Acirc Agrave Aring Atilde Auml COPY Ccedil ETH Eacute Ecirc \
    Egrave Euml GT Iacute Icirc Igrave Iuml LT Ntilde Oacute Ocirc Ograve Oslash Otilde Ouml QUOT \
    REG THORN Uacute Ucirc Ugrave Uuml Yacute aacute acirc acute aelig agrave amp aring atilde \
    auml brvbar ccedil cedil cent copy curren deg divide eacute ecirc egrave eth euml frac12 \
    frac14 frac34 gt iacute icirc iexcl igrave iquest iuml laquo lt macr micro middot nbsp not \
    ntilde oacute ocirc ograve ordf ordm oslash otilde ouml para plusmn pound quot raquo reg sect \
    shy sup1 sup2 sup3 szlig thorn times uacute ucirc ugrave uml uuml yacute yen yuml";
const LONGEST_OLD: usize = 6;

/// Puts the characters for "&amp;" and the like.
fn entities(text: &str, attribute: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        match entity(rest, attribute) {
            Some((character, length)) => {
                out.push_str(&character);
                rest = &rest[length..];
            }
            None => out.push('&'),
        }
    }
    out + rest
}

/// Reads an entity after its "&": what it stands for and how long it is.
fn entity(s: &str, attribute: bool) -> Option<(String, usize)> {
    let look_up = |name: &str| {
        let (token, mut found) = (format!("&{name};"), String::new());
        add_html_token(&mut found, token.as_bytes(), false);
        (found != token).then_some(found)
    };
    let length = |s: &str, fits: fn(&char) -> bool| s.chars().take_while(fits).count();
    if let Some(number) = s.strip_prefix('#') {
        let digits = match number.strip_prefix(['x', 'X']) {
            Some(hex) => 1 + Some(length(hex, char::is_ascii_hexdigit)).filter(|n| *n > 0)?,
            None => Some(length(number, char::is_ascii_digit)).filter(|n| *n > 0)?,
        };
        let semicolon = number[digits..].starts_with(';');
        let found = look_up(&s[..1 + digits])?;
        return Some((found, 1 + digits + usize::from(semicolon)));
    }
    let name = &s[..length(s, char::is_ascii_alphanumeric)];
    let after = s[name.len()..].chars().next();
    if after == Some(';')
        && let Some(found) = look_up(name)
    {
        return Some((found, name.len() + 1));
    }
    let old = |n: &usize| OLD.split(' ').any(|o| o == &name[..*n]);
    let longest = name.len().min(LONGEST_OLD);
    let used = match attribute {
        // There it may be the next parameter of an address.
        true => Some(name.len()).filter(|n| old(n) && !matches!(after, Some('=' | ';'))),
        false => (2..=longest).rev().find(old),
    }?;
    Some((look_up(&name[..used])?, used))
}

/// At most one space and one empty line in a row.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut breaks = 0;
    for (at, line) in text.split('\n').enumerate() {
        let line = one_space(line);
        breaks += i32::from(at > 0);
        if at > 0 && line.trim_matches(' ').is_empty() {
            continue;
        }
        match breaks {
            0 => out.push_str(&line),
            1 => out.extend(["\n", &line]),
            _ => out.extend(["\n\n", line.trim_start_matches(' ')]),
        }
        breaks = 0;
    }
    out.trim().to_owned()
}

fn one_space(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        let space = matches!(c, ' ' | '\t' | '\r' | '\x0b' | '\x0c');
        if !space {
            out.push(c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_to_text() {
        for (html, want) in [
            (
                "<html><head><style>p{}</style></head><body><p>Here are <b>the photos</b>.</p><p>\
                 <a href=\"https://pics.test/1\">Album</a></p><script>x('</p>')</script></body>",
                "Here are the photos.\n\nAlbum <https://pics.test/1>",
            ),
            ("a<br>b<BR/>c\r\nd  \t e", "a\nb\nc\nd e"),
            ("<ul><li>one<li class=x>two</ul>", "- one\n- two"),
            ("<img src=x alt='A &amp; B'><img alt=''>", "[A & B]"),
            (
                "<a href='mailto:x@y'>write</a> <a href=http://x/?a=1&copy=2&amp;b>x</a>",
                "write x <http://x/?a=1&copy=2&b>",
            ),
            (
                "1 < 2 &lt; 3 &amp;amp; &notit; &euro;&#8364;&#x80 &unknown; &",
                "1 < 2 < 3 &amp; ¬it; €€€ &unknown; &",
            ),
            (
                "a<!-- <p>no</p> -->b<!-->c<!DOCTYPE x>d<?php e ?>f</>g",
                "abcdfg",
            ),
            (
                "x<noscript><b>raw</b></noscript><textarea><i>&lt;</textarea>",
                "x<b>raw</b><i><",
            ),
            ("a\n \n\t\n  b\n c", "a\n\nb\n c"),
            ("end <b", "end"),
            ("a <", "a <"),
            ("a<!-- open", "a"),
        ] {
            assert_eq!(from_html(html), want, "{html}");
        }
    }

    #[test]
    fn transfer_encodings() {
        let text = |raw: &str, encoding, charset| decode(raw.into(), encoding, charset);
        assert_eq!(text("R3LDvMOf\r\nZQ==", "base64", "utf-8"), "Grüße");
        assert_eq!(text("R3LDvMOfZ", "base64", ""), "Grüß", "cut");
        assert_eq!(text("QQ==R3Jh", "base64", ""), "A");
        assert_eq!(text("R3Jh!AAA", "base64", ""), "Gra");
        assert_eq!(
            text("Gr=C3=BC=\r\n=C3=9fe  \r\n1=2=", "quoted-printable", ""),
            "Grüße\r\n1=2"
        );
        assert_eq!(text("Gr=FC", "quoted-printable", "iso-8859-1"), "Grü");
        assert_eq!(
            text("a=FF=FEb", "quoted-printable", "x-nobody"),
            "a\u{fffd}b"
        );
        assert_eq!(
            decode(b"\x93\xfa\x96\x7b".into(), "8bit", "Shift_JIS"),
            "日本"
        );
        assert!(undo("QUJD\r\n".into(), "base64").1);
        for broken in ["QUJ", "QUJD!", "QQ==QUJD"] {
            assert!(!undo(broken.into(), "base64").1, "{broken}");
        }
    }

    #[test]
    fn headers() {
        for (raw, want) in [
            ("plain =?", "plain =?"),
            (
                "=?utf-8?Q?Gr=C3=BC=C3=9Fe_an?= =?UTF-8?b?IGFsbGU=?= !",
                "Grüße an alle !",
            ),
            (
                "Re: =?iso-8859-1?q?=FC?= x =?iso-8859-1?q?=FC?=",
                "Re: ü x ü",
            ),
            ("=?utf-8?B?!?= =?x?Q?a?=", "=?utf-8?B?!?= =?x?Q?a?="),
        ] {
            assert_eq!(header(raw.as_bytes()), want);
        }
    }

    #[test]
    fn snippets() {
        assert_eq!(snippet(" a\r\n\tb "), "a b");
        assert_eq!(snippet(&"ü ".repeat(300)).chars().count(), SNIPPET + 1);
    }
}
