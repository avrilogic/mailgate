//! The files that are too large for a mail: `/f/<token>` is the page a mail
//! leads to, `/f/<token>/download` the file itself. Programs that open every
//! link of a mail so download nothing.

use std::collections::VecDeque;
use std::ops::Range;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::stream;
use mailgate_core::kernel::{Error, Kind, Result, fault};
use mailgate_core::mail::{Service, Source, day, format_media_type, size as in_words};

use super::ranges::{Asked, asked};
use super::{page, random};

const FILE: &str = include_str!("file.html");
const GONE: &str = include_str!("gone.html");
/// It came from a stranger to us: the browser saves it and never shows it as a
/// page of this address.
const KIND: &str = "application/octet-stream";
/// How much is read at once.
const PIECE: u64 = 256 << 10;

/// The page of a file.
pub async fn show(State(mails): State<Service>, Path(token): Path<String>) -> Response {
    private(match mails.linked_file(&token).await {
        Ok(f) => {
            let values = [
                ("name", f.info.name.clone()),
                ("size", in_words(f.info.size)),
                ("day", day(f.last_day())),
                ("href", format!("/f/{token}/download")),
            ];
            page(StatusCode::OK, FILE, &values)
        }
        Err(e) => gone(&e),
    })
}

fn private(mut answer: Response) -> Response {
    let head = answer.headers_mut();
    let cache = HeaderValue::from_static("private, no-cache");
    head.insert(header::CACHE_CONTROL, cache);
    head.insert("x-robots-tag", HeaderValue::from_static("noindex"));
    answer
}

fn gone(e: &Error) -> Response {
    let (status, title, text) = if e.is(Kind::NotFound) {
        let text =
            "Files are kept for a limited time. Ask whoever sent you the link to send it again.";
        (StatusCode::NOT_FOUND, "This file is no longer here", text)
    } else {
        tracing::error!(error = %e, "serving a file failed");
        let status = StatusCode::INTERNAL_SERVER_ERROR;
        (status, "That did not work", "Try again later.")
    };
    page(
        status,
        GONE,
        &[("title", title.into()), ("text", text.into())],
    )
}

/// The file, or the part of it that is asked for.
pub async fn download(
    State(mails): State<Service>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Response {
    let (f, source) = match mails.open_linked_file(&token).await {
        Ok(found) => found,
        Err(e) => return private(gone(&e)),
    };
    let size = f.info.size.cast_unsigned();
    // With it a browser goes on with a download only if it is the same file.
    let etag = format!("\"{}\"", f.info.sha256);
    let note = move |sent: u64, to_end| {
        let work = mails.clone();
        (mails.spawn)(Box::pin(async move {
            let noted = work.sent_linked_file(&token, sent.cast_signed(), to_end);
            if let Err(e) = noted.await {
                tracing::error!(error = %e, "noting a download failed");
            }
        }));
    };
    let answer = send(asked(&headers, &etag, size), size, source, note);
    let name = format_media_type("attachment", &[("filename", &f.info.name)]);
    let head = [
        (header::CONTENT_DISPOSITION, name),
        (
            header::CONTENT_SECURITY_POLICY,
            "sandbox; default-src 'none'".into(),
        ),
        (header::ETAG, etag),
        // nginx would take the whole file at once and pass it on in its own
        // time; then nobody would know how much arrived.
        (HeaderName::from_static("x-accel-buffering"), "no".into()),
    ];
    private((head, answer).into_response())
}

/// `note` hears how many bytes went out, and whether they were all up to the
/// end of the file. An answer with several parts does not count as that.
fn send(
    asked: Asked,
    size: u64,
    source: Box<dyn Source>,
    note: impl FnOnce(u64, bool) + Send + 'static,
) -> Response {
    const WRONG: StatusCode = StatusCode::RANGE_NOT_SATISFIABLE;
    let parts = match asked {
        Asked::Whole => vec![],
        Asked::Parts(parts) => parts,
        Asked::Same => return StatusCode::NOT_MODIFIED.into_response(),
        Asked::Other => return StatusCode::PRECONDITION_FAILED.into_response(),
        Asked::Invalid => return (WRONG, "invalid range").into_response(),
        Asked::Beyond => {
            let range = [(header::CONTENT_RANGE, format!("bytes */{size}"))];
            return (WRONG, range, "invalid range: failed to overlap").into_response();
        }
    };
    let (status, kind, range, rest, all) = match &parts[..] {
        [] => (StatusCode::OK, KIND.into(), None, file(0..size), Some(size)),
        [part] => {
            let range = Some([(header::CONTENT_RANGE, content_range(part, size))]);
            let all = (part.end == size).then_some(part.end - part.start);
            let rest = file(part.clone());
            (StatusCode::PARTIAL_CONTENT, KIND.into(), range, rest, all)
        }
        parts => {
            let boundary = random();
            let kind = format!("multipart/byteranges; boundary={boundary}");
            let rest = several(parts, size, &boundary);
            (StatusCode::PARTIAL_CONTENT, kind, None, rest, None)
        }
    };
    let length: u64 = rest.iter().map(Piece::len).sum();
    let head = [
        (header::CONTENT_TYPE, kind),
        (header::ACCEPT_RANGES, "bytes".into()),
        (header::CONTENT_LENGTH, length.to_string()),
    ];
    let sending = Sending {
        source,
        rest,
        sent: 0,
        note: Some(Box::new(move |sent| note(sent, Some(sent) == all))),
    };
    let body = stream::unfold(sending, |mut sending| async {
        let next = sending.next().await.transpose()?;
        let next = next.map_err(|e| {
            tracing::error!(error = %e, "reading a file failed");
            sending.rest.clear();
            e.to_string()
        });
        Some((next, sending))
    });
    (status, head, range, Body::from_stream(body)).into_response()
}

fn content_range(part: &Range<u64>, size: u64) -> String {
    let (from, to) = (part.start, part.end.cast_signed() - 1);
    format!("bytes {from}-{to}/{size}")
}

fn file(part: Range<u64>) -> VecDeque<Piece> {
    VecDeque::from([Piece::File(part)])
}

/// Several parts go out like the files of a form, each below a few words.
fn several(parts: &[Range<u64>], size: u64, boundary: &str) -> VecDeque<Piece> {
    let mut rest = VecDeque::new();
    let mut line = "";
    for part in parts {
        let range = content_range(part, size);
        let words =
            format!("{line}--{boundary}\r\nContent-Range: {range}\r\nContent-Type: {KIND}\r\n\r\n");
        rest.extend([Piece::Words(words), Piece::File(part.clone())]);
        line = "\r\n";
    }
    rest.push_back(Piece::Words(format!("\r\n--{boundary}--\r\n")));
    rest
}

enum Piece {
    Words(String),
    File(Range<u64>),
}

impl Piece {
    fn len(&self) -> u64 {
        match self {
            Piece::Words(words) => words.len() as u64,
            Piece::File(part) => part.end - part.start,
        }
    }
}

/// An answer on its way. The reader may leave in the middle; then it is
/// dropped, and that is when `note` hears of it, as at the end.
struct Sending {
    source: Box<dyn Source>,
    rest: VecDeque<Piece>,
    sent: u64,
    note: Option<Box<dyn FnOnce(u64) + Send>>,
}

impl Sending {
    async fn next(&mut self) -> Result<Option<Bytes>> {
        while let Some(piece) = self.rest.pop_front() {
            let next: Bytes = match piece {
                Piece::Words(words) => words.into(),
                Piece::File(part) if part.is_empty() => continue,
                Piece::File(part) => {
                    let most = PIECE.min(part.end - part.start) as usize;
                    let data = self.source.read(part.start, most).await?;
                    if data.is_empty() {
                        return Err(fault("the file is shorter than it was"));
                    }
                    let from = part.start + data.len() as u64;
                    self.rest.push_front(Piece::File(from..part.end));
                    data.into()
                }
            };
            self.sent += next.len() as u64;
            return Ok(Some(next));
        }
        Ok(None)
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        if let Some(note) = self.note.take().filter(|_| self.sent > 0) {
            note(self.sent);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};

    use http_body_util::BodyExt;
    use mailgate_core::kernel::async_trait;

    use super::*;

    struct Letters(Vec<u8>);

    #[async_trait]
    impl Source for Letters {
        async fn read(&mut self, offset: u64, most: usize) -> Result<Vec<u8>> {
            let rest = self.0.get(offset as usize..).unwrap_or_default();
            Ok(rest[..rest.len().min(most)].to_vec())
        }
    }

    /// Asks for a part of `size` letters, of which the disk has `there`.
    fn ask(asked: Asked, size: u64, there: usize) -> (Response, Receiver<(u64, bool)>) {
        let letters = (b'a'..=b'z').cycle().take(there).collect();
        let (tell, told) = channel();
        let note = move |sent, to_end| tell.send((sent, to_end)).unwrap();
        (send(asked, size, Box::new(Letters(letters)), note), told)
    }

    fn header<'a>(answer: &'a Response, name: &str) -> &'a str {
        answer
            .headers()
            .get(name)
            .map_or("", |v| v.to_str().unwrap())
    }

    #[tokio::test]
    async fn answers_and_what_is_noted() {
        let part = |r| Asked::Parts(vec![r]);
        for (asked, status, range, body, noted) in [
            (Asked::Whole, 200, "", "abcdefghij", Some((10, true))),
            (part(0..4), 206, "bytes 0-3/10", "abcd", Some((4, false))),
            (part(4..10), 206, "bytes 4-9/10", "efghij", Some((6, true))),
            (part(10..10), 206, "bytes 10-9/10", "", None),
            (Asked::Same, 304, "", "", None),
            (Asked::Other, 412, "", "", None),
            (Asked::Invalid, 416, "", "invalid range", None),
            (
                Asked::Beyond,
                416,
                "bytes */10",
                "invalid range: failed to overlap",
                None,
            ),
        ] {
            let what = format!("{asked:?}");
            let (answer, told) = ask(asked, 10, 10);
            assert_eq!(answer.status(), status, "{what}");
            assert_eq!(header(&answer, "content-range"), range, "{what}");
            if status < 300 {
                assert_eq!(header(&answer, "content-length"), body.len().to_string());
                assert_eq!(header(&answer, "content-type"), KIND);
                assert_eq!(header(&answer, "accept-ranges"), "bytes");
            }
            let sent = answer.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(sent, body, "{what}");
            assert_eq!(told.try_recv().ok(), noted, "{what}");
        }
    }

    #[tokio::test]
    async fn several_parts() {
        let (answer, told) = ask(Asked::Parts(vec![0..2, 8..10]), 10, 10);
        assert_eq!(answer.status(), 206);
        let length = header(&answer, "content-length").to_owned();
        let kind = header(&answer, "content-type").to_owned();
        let boundary = kind
            .strip_prefix("multipart/byteranges; boundary=")
            .unwrap();
        let sent = answer.into_body().collect().await.unwrap().to_bytes();
        let want = format!(
            "--{boundary}\r\nContent-Range: bytes 0-1/10\r\nContent-Type: {KIND}\r\n\r\nab\r\n\
             --{boundary}\r\nContent-Range: bytes 8-9/10\r\nContent-Type: {KIND}\r\n\r\nij\r\n\
             --{boundary}--\r\n"
        );
        assert_eq!(sent, want);
        assert_eq!(length, want.len().to_string());
        assert_eq!(told.try_recv(), Ok((want.len() as u64, false)));
    }

    #[tokio::test]
    async fn a_reader_that_leaves() {
        let size = 3 * PIECE;
        let (answer, told) = ask(Asked::Whole, size, size as usize);
        let mut body = answer.into_body();
        body.frame().await.unwrap().unwrap();
        body.frame().await.unwrap().unwrap();
        assert!(told.try_recv().is_err());
        drop(body);
        assert_eq!(told.try_recv(), Ok((2 * PIECE, false)));
        // Who asks only for the head takes nothing.
        let (answer, told) = ask(Asked::Whole, size, size as usize);
        drop(answer);
        assert!(told.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_file_that_ends_too_soon() {
        let (answer, told) = ask(Asked::Whole, 10, 4);
        assert!(answer.into_body().collect().await.is_err());
        assert_eq!(told.try_recv(), Ok((4, false)));
    }
}
