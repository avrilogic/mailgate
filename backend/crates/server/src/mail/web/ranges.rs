//! Which part of a file a request asks for (RFC 9110, conditions and ranges).

use std::ops::Range;

use axum::http::{HeaderMap, HeaderName, header};

/// More ranges than this are an attack; then the whole file goes out.
const MOST: usize = 200;

#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    /// The reader has it already.
    Same,
    /// The reader wants another file than this.
    Other,
    /// The header makes no sense.
    Invalid,
    /// The file ends before.
    Beyond,
    Whole,
    Parts(Vec<Range<u64>>),
}

/// Reads the headers about a file that never changes. `etag` names it, in
/// quotes.
pub fn asked(headers: &HeaderMap, etag: &str, size: u64) -> Asked {
    let header = |name: HeaderName| headers.get(name).and_then(|v| v.to_str().ok());
    let named = |tags: &str, weak: bool| {
        tags.split(',').map(str::trim).any(|tag| {
            let tag = tag.strip_prefix("W/").filter(|_| weak).unwrap_or(tag);
            tag == "*" || tag == etag
        })
    };
    if header(header::IF_MATCH).is_some_and(|tags| !named(tags, false)) {
        return Asked::Other;
    }
    if header(header::IF_NONE_MATCH).is_some_and(|tags| named(tags, true)) {
        return Asked::Same;
    }
    let same = header(header::IF_RANGE).is_none_or(|tag| tag.trim() == etag);
    match header(header::RANGE).filter(|_| same) {
        Some(ranges) => parts(ranges, size),
        None => Asked::Whole,
    }
}

fn parts(header: &str, size: u64) -> Asked {
    let Some(list) = header.strip_prefix("bytes=") else {
        return Asked::Invalid;
    };
    if list.split(',').count() > MOST {
        return Asked::Whole;
    }
    let (mut parts, mut beyond) = (vec![], false);
    for range in list.split(',').map(str::trim).filter(|r| !r.is_empty()) {
        match part(range, size) {
            Some(part) if part.start >= size && !range.starts_with('-') => beyond = true,
            Some(part) => parts.push(part),
            None => return Asked::Invalid,
        }
    }
    // Some clients ask for a range of everything, an empty file too.
    if parts.is_empty() && beyond && size > 0 {
        return Asked::Beyond;
    }
    // Together more than the file: an attack again, or a strange client.
    match parts.is_empty() || parts.iter().map(|p| p.end - p.start).sum::<u64>() > size {
        true => Asked::Whole,
        false => Asked::Parts(parts),
    }
}

/// One range: `1-5`, `1-`, or `-5` for the last five bytes.
fn part(range: &str, size: u64) -> Option<Range<u64>> {
    let (from, to) = range.split_once('-')?;
    let number = |s: &str| -> Option<u64> {
        let digits = s.bytes().all(|b| b.is_ascii_digit());
        s.parse().ok().filter(|_| digits)
    };
    match (from.trim(), to.trim()) {
        ("", last) => Some(size.saturating_sub(number(last)?)..size),
        (from, "") => Some(number(from)?..size),
        (from, to) => {
            let (from, to) = (number(from)?, number(to)?);
            (from <= to).then(|| from..size.min(to.saturating_add(1)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ETAG: &str = "\"abc\"";

    fn one(part: Range<u64>) -> Asked {
        Asked::Parts(vec![part])
    }

    fn ask(headers: &[(HeaderName, &str)]) -> Asked {
        let headers = headers.iter().map(|(k, v)| (k.clone(), v.parse().unwrap()));
        asked(&headers.collect(), ETAG, 10)
    }

    #[test]
    fn ranges() {
        let many = format!("bytes={}", "0-0,".repeat(MOST));
        for (range, want) in [
            ("bytes=0-4", one(0..5)),
            ("bytes=2-", one(2..10)),
            ("bytes=-3", one(7..10)),
            ("bytes=-30", one(0..10)),
            ("bytes=-0", one(10..10)),
            ("bytes=8-99", one(8..10)),
            ("bytes= 0 - 1 ,, 4-5", Asked::Parts(vec![0..2, 4..6])),
            ("bytes=0-1,20-30", one(0..2)),
            ("bytes=10-", Asked::Beyond),
            ("bytes=10-,20-30", Asked::Beyond),
            ("bytes=0-7,2-9", Asked::Whole),
            ("bytes=", Asked::Whole),
            (&many, Asked::Whole),
            ("bytes=5-2", Asked::Invalid),
            ("bytes=5", Asked::Invalid),
            ("bytes=-", Asked::Invalid),
            ("bytes=--5", Asked::Invalid),
            ("bytes=+1-2", Asked::Invalid),
            ("bytes=a-b", Asked::Invalid),
            ("lines=1-2", Asked::Invalid),
        ] {
            assert_eq!(ask(&[(header::RANGE, range)]), want, "{range}");
        }
        let range = HeaderMap::from_iter([(header::RANGE, "bytes=0-5".parse().unwrap())]);
        assert_eq!(asked(&range, ETAG, 0), Asked::Whole);
    }

    #[test]
    fn conditions() {
        let some = || one(0..5);
        for (name, value, want) in [
            (header::IF_RANGE, ETAG, some()),
            (header::IF_RANGE, "\"other\"", Asked::Whole),
            (header::IF_RANGE, "W/\"abc\"", Asked::Whole),
            (
                header::IF_RANGE,
                "Tue, 01 Dec 2026 10:00:00 GMT",
                Asked::Whole,
            ),
            (header::IF_MATCH, ETAG, some()),
            (header::IF_MATCH, "*", some()),
            (header::IF_MATCH, "\"x\", \"abc\"", some()),
            (header::IF_MATCH, "W/\"abc\"", Asked::Other),
            (header::IF_MATCH, "\"other\"", Asked::Other),
            (header::IF_NONE_MATCH, ETAG, Asked::Same),
            (header::IF_NONE_MATCH, "W/\"abc\"", Asked::Same),
            (header::IF_NONE_MATCH, "*", Asked::Same),
            (header::IF_NONE_MATCH, "\"other\"", some()),
        ] {
            let what = format!("{name}: {value}");
            assert_eq!(
                ask(&[(header::RANGE, "bytes=0-4"), (name, value)]),
                want,
                "{what}"
            );
        }
    }
}
