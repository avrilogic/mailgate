//! What an e-mail address is (RFC 5322), for every module that takes one.

/// Reads one address, with or without a display name and comments, and returns
/// it as `local@domain`; none if it is none.
pub fn parse(text: &str) -> Option<String> {
    let bare = |p: &mut Parser| {
        let found = p.addr_spec()?;
        p.at_end().then_some(found)
    };
    if let Some(found) = bare(&mut Parser::new(text)) {
        return Some(found);
    }
    let mut p = Parser::new(text);
    p.phrase()?;
    p.eat('<')?;
    let found = p.addr_spec()?;
    p.eat('>')?;
    p.at_end().then_some(found)
}

struct Parser<'a> {
    rest: &'a str,
}

/// What may stand in a word without quotes.
fn in_atom(c: char) -> bool {
    c.is_alphanumeric() || !c.is_ascii() && !c.is_control() || "!#$%&'*+-/=?^_`{|}~".contains(c)
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        let mut p = Parser { rest: text };
        p.skip();
        p
    }

    /// Skips white space and comments.
    fn skip(&mut self) -> bool {
        loop {
            self.rest = self.rest.trim_start_matches([' ', '\t', '\r', '\n']);
            if !self.rest.starts_with('(') {
                return true;
            }
            let (mut depth, mut escaped, mut end) = (0, false, None);
            for (i, c) in self.rest.char_indices() {
                match c {
                    _ if escaped => escaped = false,
                    '\\' => escaped = true,
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    end = Some(i + 1);
                    break;
                }
            }
            match end {
                Some(end) => self.rest = &self.rest[end..],
                None => return false,
            }
        }
    }

    fn at_end(&mut self) -> bool {
        self.skip() && self.rest.is_empty()
    }

    fn eat(&mut self, c: char) -> Option<()> {
        self.skip();
        self.rest = self.rest.strip_prefix(c)?;
        Some(())
    }

    fn take(&mut self, fits: impl Fn(char) -> bool) -> &'a str {
        let end = self.rest.find(|c| !fits(c)).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        word
    }

    /// Words with dots between them.
    fn dot_atom(&mut self) -> Option<String> {
        let word = self.take(|c| in_atom(c) || c == '.');
        let good = !word.is_empty() && word.split('.').all(|part| !part.is_empty());
        good.then(|| word.to_owned())
    }

    fn quoted(&mut self) -> Option<String> {
        let inner = self.rest.strip_prefix('"')?;
        let (mut out, mut escaped) = (String::new(), false);
        for (i, c) in inner.char_indices() {
            match c {
                _ if escaped => {
                    out.push(c);
                    escaped = false;
                }
                '\\' => escaped = true,
                '"' => {
                    self.rest = &inner[i + 1..];
                    return Some(out);
                }
                c if c.is_control() && c != '\t' => return None,
                c => out.push(c),
            }
        }
        None
    }

    fn addr_spec(&mut self) -> Option<String> {
        self.skip();
        let local = match self.rest.starts_with('"') {
            true => self.quoted().filter(|s| !s.is_empty())?,
            false => self.dot_atom()?,
        };
        self.rest = self.rest.strip_prefix('@')?;
        let domain = match self.rest.strip_prefix('[') {
            Some(inner) => {
                let end = inner.find(']')?;
                let literal = &inner[..end];
                let good = literal
                    .chars()
                    .all(|c| !c.is_control() && !"[\\ ".contains(c));
                self.rest = good.then(|| &inner[end + 1..])?;
                format!("[{literal}]")
            }
            None => self.dot_atom()?,
        };
        Some(format!("{local}@{domain}"))
    }

    /// The name before an address in angle brackets; it may be missing.
    fn phrase(&mut self) -> Option<()> {
        loop {
            self.skip();
            match self.rest.chars().next()? {
                '<' => return Some(()),
                '"' => {
                    self.quoted()?;
                }
                // Dots are not right here, and common.
                c if in_atom(c) || c == '.' => {
                    self.take(|c| in_atom(c) || c == '.');
                }
                _ => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn addresses() {
        for (text, want) in [
            ("anna@example.org", "anna@example.org"),
            ("  Anna Berg <Anna@Example.org> ", "Anna@Example.org"),
            ("\"Berg, Anna\" <anna@example.org>", "anna@example.org"),
            ("J. Doe <j.doe+tag@example.org>", "j.doe+tag@example.org"),
            ("<anna@example.org>", "anna@example.org"),
            ("anna@example.org (Anna)", "anna@example.org"),
            ("anna@localhost", "anna@localhost"),
            ("anna@[192.0.2.1]", "anna@[192.0.2.1]"),
            ("\"a b\"@example.org", "a b@example.org"),
            ("jürgen@exämple.org", "jürgen@exämple.org"),
        ] {
            assert_eq!(parse(text).as_deref(), Some(want), "{text}");
        }
        for text in [
            "",
            "anna",
            "anna@",
            "@example.org",
            "anna@example.org, bob@example.org",
            "anna berg@example.org",
            "anna..berg@example.org",
            ".anna@example.org",
            "anna@example.org.",
            "Anna <anna@example.org",
            "anna@example.org>",
            "anna@example.org\r\nBcc: eve@example.org",
            "Anna anna@example.org",
            "a@b@example.org",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }
}
