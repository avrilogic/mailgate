//! Reports that agents write.

use sha2::{Digest, Sha256};

use crate::kernel::{Actor, Result, to_end};

use super::service::not_set_up;
use super::{Kind, Meta, Report, Service, Target, invalid};

const MAX_REQUEST_ID: usize = 64;
const MAX_TOOL: usize = 100;

impl Service {
    /// Whether agents may report. Their reports go to the operator only: an
    /// agent does not decide that something leaves the installation for the
    /// author.
    pub fn from_agents(&self) -> bool {
        self.inbox.is_some()
    }

    /// Sends an agent's report to the operator and returns its number. The same
    /// request id sends nothing twice.
    pub async fn submit_from_agent(
        &self,
        actor: &Actor,
        r: Report,
        request_id: &str,
    ) -> Result<i32> {
        let (s, actor, id) = (self.clone(), actor.clone(), request_id.trim().to_owned());
        to_end(self.spawn, async move {
            let tool = r.tool.trim().to_owned();
            let done = s.send_from_agent(&actor, r, id).await;
            let failure = done.as_ref().err();
            s.audit
                .record(&actor, "report_issue", None, &tool, failure)
                .await;
            done
        })
        .await
    }

    async fn send_from_agent(&self, actor: &Actor, r: Report, mut id: String) -> Result<i32> {
        let Some(inbox) = &self.inbox else {
            return Err(not_set_up());
        };
        if matches!(r.kind, None | Some(Kind::Question)) {
            return Err(invalid("kind must be bug, idea or note"));
        }
        let tool = r.tool.trim();
        for (what, text, most) in [
            ("tool", tool, MAX_TOOL),
            ("request_id", &id, MAX_REQUEST_ID),
        ] {
            if text.chars().count() > most {
                let msg = format!("{what} may have at most {most} characters");
                return Err(invalid(msg));
            }
        }
        let r = Report {
            kind: r.kind,
            title: mask(&r.title),
            text: mask(&r.text),
            tool: mask(tool),
            ..Report::default()
        };
        let r = r.clean()?;
        // An agent that loops does not use up what the person may send.
        self.allow(actor.connection.unwrap_or_default())?;
        if id.is_empty() {
            id = (self.new_id)().to_string();
        }
        // Two people may choose the same id; postgate knows only one mailgate.
        let sum = Sha256::digest(format!("{}\n{id}", actor.id));
        let meta = Meta {
            request_id: sum.iter().map(|b| format!("{b:02x}")).collect(),
            reporter: Some(actor.id),
            app_version: self.version.clone(),
            agent: true,
            ..Meta::default()
        };
        let ticket = inbox.submit(&r, &meta).await?;
        Ok(self.keep(actor, Target::Operator, r, ticket).await)
    }
}

/// Takes out what has no place in a report although an agent may paste it:
/// addresses, and strings that look like a key or token. Ids (36 characters)
/// stay, they help to find the call.
fn mask(text: &str) -> String {
    mask_secrets(&mask_addresses(text))
}

/// Whether it can be part of an address, on either side of the `@`.
fn of_address(c: char) -> bool {
    !matches!(
        c,
        ' ' | '\t'
            | '\n'
            | '\x0c'
            | '\r'
            | '<'
            | '>'
            | '"'
            | '\''
            | '('
            | ')'
            | ','
            | ';'
            | ':'
            | '@'
    )
}

fn mask_addresses(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(at) = rest.find('@') {
        let (before, after) = (&rest[..at], &rest[at + 1..]);
        let name = before.trim_end_matches(of_address);
        match domain(after) {
            Some(length) if name.len() < at => {
                out.push_str(name);
                out.push_str("[address removed]");
                rest = &after[length..];
            }
            _ => {
                out.push_str(&rest[..=at]);
                rest = after;
            }
        }
    }
    out + rest
}

/// How long the domain at the start of the text is: up to the last dot that at
/// least two letters follow, and these letters.
fn domain(text: &str) -> Option<usize> {
    let rest = text.trim_start_matches(of_address);
    let host = &text[..text.len() - rest.len()];
    host.rmatch_indices('.')
        .filter(|(dot, _)| *dot > 0)
        .find_map(|(dot, _)| {
            let end = &host[dot + 1..];
            let letters = end.chars().take_while(|c| c.is_alphabetic());
            let (count, length) = letters.fold((0, 0), |(n, l), c| (n + 1, l + c.len_utf8()));
            (count >= 2).then_some(dot + 1 + length)
        })
}

fn mask_secrets(text: &str) -> String {
    let (mut out, mut rest, mut in_word) = (String::new(), text, false);
    while let Some(c) = rest.chars().next() {
        let length = match secret(rest, in_word) {
            0 => {
                out.push(c);
                c.len_utf8()
            }
            length => {
                out.push_str("[removed]");
                length
            }
        };
        in_word = rest.as_bytes()[length - 1].is_ascii_alphanumeric()
            || rest.as_bytes()[length - 1] == b'_';
        rest = &rest[length..];
    }
    out
}

/// How long the key or token at the start of the text is: a word of 26
/// characters in base32, or at least 40 characters in base64.
fn secret(text: &str, in_word: bool) -> usize {
    let run = |of: fn(u8) -> bool| text.bytes().take_while(|b| of(*b)).count();
    let word = run(|b| b.is_ascii_alphanumeric() || b == b'_');
    let base32 = run(|b| matches!(b, b'A'..=b'Z' | b'2'..=b'7'));
    if !in_word && word == 26 && base32 == 26 {
        return 26;
    }
    match run(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'/' | b'-')) {
        ..40 => 0,
        long => {
            let end = text[long..].bytes().take(2);
            long + end.take_while(|b| *b == b'=').count()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_has_no_place_in_a_report() {
        const BASE32: &str = "ABCDEFGHIJKLMNOPQRSTUVWX27";
        let long = "a1-_/".repeat(8);
        for (text, want) in [
            ("Anna <anna@mail.example.org>.", "Anna <[address removed]>."),
            // Up to the last dot with two letters after it.
            ("an.na@exämple.örg.1, x", "[address removed].1, x"),
            ("a@b@example.org", "a@[address removed]"),
            ("a@b.com1@c.de", "[address removed][address removed]"),
            (&format!("x {BASE32}"), "x [removed]"),
            (&format!("{BASE32}-{BASE32}"), "[removed]-[removed]"),
            (&format!("é{long}==="), "é[removed]="),
        ] {
            assert_eq!(mask(text), want, "{text}");
        }
        for stays in [
            "7 @ 9, a@b, @example.org, a@.org, a@b.c",
            // Not a word of its own, and not of this alphabet.
            &format!("_{BASE32} {BASE32}A {}", BASE32.to_lowercase()),
            &long[1..],
        ] {
            assert_eq!(mask(stays), stays);
        }
    }
}
