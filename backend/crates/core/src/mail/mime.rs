//! How a message is written down (RFC 5322, 2045 to 2047, 2231).

use std::fmt::Write;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const HEX: &[u8; 16] = b"0123456789ABCDEF";

fn push_hex(out: &mut String, sign: char, b: u8) {
    out.push(sign);
    out.push(HEX[usize::from(b >> 4)].into());
    out.push(HEX[usize::from(b & 15)].into());
}

fn needs_encoding(s: &str) -> bool {
    s.chars().any(|c| !(' '..='~').contains(&c) && c != '\t')
}

/// Writes words into a header. What is not ASCII becomes encoded words of at
/// most 75 characters.
pub fn encoded_words(s: &str) -> String {
    const MOST: usize = 75 - "=?UTF-8?q?".len() - "?=".len();
    if !needs_encoding(s) {
        return s.to_owned();
    }
    let mut out = String::from("=?utf-8?q?");
    let mut length = 0;
    for c in s.chars() {
        let plain = (' '..='~').contains(&c) && !"=?_".contains(c);
        let long = if plain { 1 } else { 3 * c.len_utf8() };
        if length + long > MOST {
            out.push_str("?= =?utf-8?q?");
            length = 0;
        }
        length += long;
        match c {
            ' ' => out.push('_'),
            c if plain => out.push(c),
            c => {
                for b in c.encode_utf8(&mut [0; 4]).bytes() {
                    push_hex(&mut out, '=', b);
                }
            }
        }
    }
    out + "?="
}

/// Writes text as quoted-printable, in lines of at most 76 characters.
pub fn quoted_printable(text: &str) -> String {
    const MOST: usize = 75;
    fn put(out: &mut String, line: &mut usize, b: u8, encode: bool) {
        let long = if encode { 3 } else { 1 };
        if *line + long > MOST {
            out.push_str("=\r\n");
            *line = 0;
        }
        *line += long;
        match encode {
            true => push_hex(out, '=', b),
            false => out.push(b.into()),
        }
    }
    let text = text.replace("\r\n", "\n");
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push_str("\r\n");
        }
        let (bytes, mut length) = (line.as_bytes(), 0);
        for (i, b) in bytes.iter().enumerate() {
            let last = i + 1 == bytes.len();
            let plain =
                matches!(b, b'!'..=b'~') && *b != b'=' || matches!(b, b' ' | b'\t') && !last;
            put(&mut out, &mut length, *b, !plain);
        }
    }
    out
}

/// Writes bytes as base64, in lines of 76 characters.
pub fn base64_lines(data: &[u8]) -> String {
    let all = STANDARD.encode(data);
    let mut out = String::with_capacity(all.len() + all.len() / 38 + 2);
    let mut rest = all.as_str();
    while rest.len() > 76 {
        let (line, more) = rest.split_at(76);
        out.push_str(line);
        out.push_str("\r\n");
        rest = more;
    }
    out + rest + "\r\n"
}

fn is_special(b: u8) -> bool {
    b"()<>@,;:\\\"/[]?=".contains(&b)
}

fn is_token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic() && !is_special(b))
}

/// A content type: its name in lower case, and its parameters.
pub type MediaType = (String, Vec<(String, String)>);

/// Reads a content type with its parameters; none if it is none.
pub fn parse_media_type(s: &str) -> Option<MediaType> {
    let (name, mut rest) = match s.split_once(';') {
        Some((name, rest)) => (name, rest),
        None => (s, ""),
    };
    let name = name.trim().to_lowercase();
    let good = match name.split_once('/') {
        Some((major, minor)) => is_token(major) && is_token(minor),
        None => is_token(&name),
    };
    if !good {
        return None;
    }
    let mut params: Vec<(String, String)> = Vec::new();
    loop {
        rest = rest.trim_start_matches([' ', '\t', '\r', '\n', ';']);
        if rest.is_empty() {
            return Some((name, params));
        }
        let (key, after) = rest.split_once('=')?;
        let key = key.trim().to_lowercase();
        let after = after.trim_start();
        let value = match after.strip_prefix('"') {
            Some(inner) => {
                let (mut value, mut escaped, mut end) = (String::new(), false, None);
                for (i, c) in inner.char_indices() {
                    match c {
                        '\r' | '\n' => return None,
                        _ if escaped => {
                            value.push(c);
                            escaped = false;
                        }
                        '\\' => escaped = true,
                        '"' => {
                            end = Some(i + 1);
                            break;
                        }
                        c => value.push(c),
                    }
                }
                rest = &inner[end?..];
                value
            }
            None => {
                let end = after.find([';', ' ', '\t']).unwrap_or(after.len());
                rest = &after[end..];
                after[..end].to_owned()
            }
        };
        let more = rest.trim_start();
        let good = is_token(&key) && (more.is_empty() || more.starts_with(';'));
        if !good || value.contains(['\r', '\n']) || params.iter().any(|(k, _)| *k == key) {
            return None;
        }
        params.push((key, value));
    }
}

/// Writes a value of a header with parameters, such as `text/plain; name=a.txt`.
pub fn format_media_type(name: &str, params: &[(&str, &str)]) -> String {
    let mut params = params.to_vec();
    params.sort_unstable();
    let mut out = name.to_lowercase();
    for (key, value) in params {
        let _ = write!(out, "; {key}");
        if needs_encoding(value) {
            out.push_str("*=utf-8''");
            for b in value.bytes() {
                match b.is_ascii_graphic() && !b"*'%".contains(&b) && !is_special(b) {
                    true => out.push(b.into()),
                    false => push_hex(&mut out, '%', b),
                }
            }
        } else if is_token(value) {
            let _ = write!(out, "={value}");
        } else {
            let value = value.replace('\\', "\\\\").replace('"', "\\\"");
            let _ = write!(out, "=\"{value}\"");
        }
    }
    out
}

/// What the ending of a file's name suggests.
pub fn type_by_ending(name: &str) -> Option<&'static str> {
    let (_, ending) = name.rsplit_once('.')?;
    Some(match ending.to_ascii_lowercase().as_str() {
        "ai" | "eps" | "ps" => "application/postscript",
        "apk" => "application/vnd.android.package-archive",
        "apng" => "image/apng",
        "avif" => "image/avif",
        "bin" | "com" | "exe" => "application/octet-stream",
        "bmp" => "image/bmp",
        "css" => "text/css; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "ehtml" | "htm" | "html" | "shtml" => "text/html; charset=utf-8",
        "eml" => "message/rfc822",
        "flac" => "audio/flac",
        "gif" => "image/gif",
        "gz" => "application/gzip",
        "ico" => "image/vnd.microsoft.icon",
        "ics" => "text/calendar; charset=utf-8",
        "jfif" | "jpeg" | "jpg" | "pjp" | "pjpeg" => "image/jpeg",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "m4a" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "oga" | "ogg" | "opus" => "audio/ogg",
        "ogv" => "video/ogg",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "rdf" => "application/rdf+xml",
        "rtf" => "application/rtf",
        "svg" => "image/svg+xml",
        "text" | "txt" => "text/plain; charset=utf-8",
        "tif" | "tiff" => "image/tiff",
        "vtt" => "text/vtt; charset=utf-8",
        "wasm" => "application/wasm",
        "wav" => "audio/wav",
        "weba" => "audio/webm",
        "webm" => "video/webm",
        "webp" => "image/webp",
        "xbl" | "xml" | "xsl" => "text/xml; charset=utf-8",
        "xbm" => "image/x-xbitmap",
        "xht" | "xhtml" => "application/xhtml+xml",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "zip" => "application/zip",
        _ => return None,
    })
}

/// Parts with a line between them that nothing in them has.
pub struct Parts {
    boundary: String,
    out: Vec<u8>,
}

impl Parts {
    /// `boundary` has to be random.
    pub fn new(boundary: String) -> Parts {
        Parts {
            boundary,
            out: Vec::new(),
        }
    }

    pub fn add(&mut self, headers: &[(&str, &str)], body: &[u8]) {
        let before = if self.out.is_empty() { "" } else { "\r\n" };
        let mut head = format!("{before}--{}\r\n", self.boundary);
        for (name, value) in headers {
            let _ = write!(head, "{name}: {value}\r\n");
        }
        head.push_str("\r\n");
        self.out.extend_from_slice(head.as_bytes());
        self.out.extend_from_slice(body);
    }

    /// The content type that names the boundary, and the whole.
    pub fn end(mut self, kind: &str) -> (String, Vec<u8>) {
        let end = format!("\r\n--{}--\r\n", self.boundary);
        self.out.extend_from_slice(end.as_bytes());
        let kind = format!("multipart/{kind}; boundary=\"{}\"", self.boundary);
        (kind, self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_in_headers() {
        assert_eq!(encoded_words("Hello = you?"), "Hello = you?");
        assert_eq!(encoded_words("Grüße"), "=?utf-8?q?Gr=C3=BC=C3=9Fe?=");
        let long = encoded_words(&"ä ".repeat(40));
        assert!(long.split(' ').all(|w| w.len() <= 75), "{long}");
        assert!(long.starts_with("=?utf-8?q?=C3=A4_=C3=A4_"));
    }

    #[test]
    fn text_as_quoted_printable() {
        assert_eq!(quoted_printable("a=b \nü\r\n"), "a=3Db=20\r\n=C3=BC\r\n");
        let long = quoted_printable(&"x".repeat(200));
        assert!(long.split("\r\n").all(|l| l.len() <= 76), "{long}");
        assert_eq!(long.replace("=\r\n", ""), "x".repeat(200));
    }

    #[test]
    fn media_types() {
        let parsed =
            parse_media_type("Text/Plain; charset=utf-8; name=\"a \\\"b\\\".txt\"").unwrap();
        assert_eq!(parsed.0, "text/plain");
        assert_eq!(parsed.1[0], ("charset".into(), "utf-8".into()));
        assert_eq!(parsed.1[1], ("name".into(), "a \"b\".txt".into()));
        for bad in [
            "",
            "a b/c",
            "application/zip\r\nBcc: x",
            "a/b; x",
            "a/b; n=\"x",
        ] {
            assert!(parse_media_type(bad).is_none(), "{bad:?}");
        }
        let write = |name| format_media_type("attachment", &[("filename", name)]);
        assert_eq!(write("a.pdf"), "attachment; filename=a.pdf");
        assert_eq!(
            write("a \"b\".pdf"),
            "attachment; filename=\"a \\\"b\\\".pdf\""
        );
        assert_eq!(
            write("Ü 1.pdf"),
            "attachment; filename*=utf-8''%C3%9C%201.pdf"
        );
    }
}
