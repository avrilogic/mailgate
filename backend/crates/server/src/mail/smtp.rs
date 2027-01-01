//! Logs in to and sends through the SMTP server of a mailbox.

use std::collections::HashMap;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use mailgate_core::kernel::{Error, Kind, Result, async_trait, refusal};
use mailgate_core::mail::{Login, Security, Smtp, fits_server};
use rustls::ClientConfig;
use tokio::time::timeout;

use super::wire::{self, Wire, broken};
use crate::netguard::Guard;

/// For a whole call, without the time the message itself takes.
const CALL: Duration = Duration::from_secs(60);
const GOODBYE: Duration = Duration::from_secs(5);
const MAX_LINE: usize = 2000;
const MAX_REPLY: usize = 64 << 10;
/// What goes out at once of a message.
const CHUNK: usize = 64 << 10;

pub struct Client {
    pub guard: Guard,
    pub tls: Arc<ClientConfig>,
    /// The name mailgate gives in EHLO.
    pub hello: String,
}

impl Client {
    /// Connects and logs in; `size` is how much is to be sent.
    async fn open(&self, l: &Login, size: usize) -> Result<Session> {
        let server = &l.smtp;
        let mut wire = Wire::open(&self.guard, &self.tls, "SMTP", server, CALL).await?;
        wire.allow(size);
        let mut s = Session {
            wire,
            extensions: HashMap::new(),
        };
        let refused = |msg: String| refusal(Kind::Precondition, msg);
        let no_hello = |e: Failed| {
            let host = &server.host;
            refused(format!(
                "the SMTP server {host} refused the greeting: {}",
                e.words()
            ))
        };
        if server.security == Security::Tls {
            s.greeting().await.map_err(no_hello)?;
        } else {
            let asked = s.start_tls(&self.hello).await;
            asked.map_err(|e| wire::failed("STARTTLS", "SMTP", server, &e.words()))?;
            let secured = s.wire.secure(&self.tls, &server.host).await;
            s.wire = secured.map_err(|e| no_hello(e.into()))?;
        }
        s.hello(&self.hello).await.map_err(no_hello)?;
        s.login(&l.username, &l.password).await.map_err(|e| {
            refused(format!(
                "the SMTP server refused the login for {} ({}); check the user name and the app password",
                l.username,
                e.words()
            ))
        })?;
        Ok(s)
    }
}

#[async_trait]
impl Smtp for Client {
    async fn check(&self, l: &Login) -> Result<()> {
        self.max_message(l).await.map(drop)
    }

    async fn max_message(&self, l: &Login) -> Result<i64> {
        let mut s = self.open(l, 0).await?;
        s.quit().await;
        Ok(s.max_message())
    }

    async fn send(&self, l: &Login, from: &str, to: &[String], msg: &[u8]) -> Result<()> {
        let mut s = self.open(l, msg.len()).await?;
        let fits = fits_server(msg.len(), s.max_message());
        if fits.is_ok() {
            s.send(from, to, msg).await?;
        }
        s.quit().await;
        fits
    }
}

struct Session {
    wire: Wire,
    /// What the server offers in EHLO, with its parameters.
    extensions: HashMap<String, String>,
}

struct Reply {
    code: String,
    text: String,
}

enum Failed {
    /// The server said no.
    Refused(Reply),
    /// Nobody knows what the server did.
    Broken(io::Error),
}

impl Session {
    async fn greeting(&mut self) -> std::result::Result<Reply, Failed> {
        self.reply().await?.expect("220")
    }

    /// Asks for TLS; the handshake comes next.
    async fn start_tls(&mut self, name: &str) -> std::result::Result<Reply, Failed> {
        self.greeting().await?;
        self.hello(name).await?;
        if !self.extensions.contains_key("STARTTLS") {
            return Err(broken("the server does not offer STARTTLS").into());
        }
        self.command("STARTTLS").await?.expect("220")
    }

    async fn hello(&mut self, name: &str) -> std::result::Result<(), Failed> {
        let mut reply = self.command(&format!("EHLO {name}")).await?;
        if reply.code == "500" || reply.code == "502" {
            reply = self.command(&format!("HELO {name}")).await?;
        }
        let offers = reply.expect("250")?.text;
        let offers = offers.lines().skip(1).map(|line| {
            let (name, parameters) = line.split_once(' ').unwrap_or((line, ""));
            (name.to_owned(), parameters.to_owned())
        });
        self.extensions = offers.collect();
        Ok(())
    }

    async fn login(&mut self, user: &str, password: &str) -> std::result::Result<(), Failed> {
        let secret = BASE64_STANDARD.encode(format!("\0{user}\0{password}"));
        // RFC 4954: a command has at most 512 bytes.
        let reply = if secret.len() < 500 {
            self.command(&format!("AUTH PLAIN {secret}")).await?
        } else {
            self.command("AUTH PLAIN").await?.expect("334")?;
            self.command(&secret).await?
        };
        // A server that repeats the command must not show the password.
        let text = reply.text.replace(&secret, "...");
        Reply { text, ..reply }.expect("235").map(drop)
    }

    /// The largest message the server takes (RFC 1870); 0 if it names no limit.
    fn max_message(&self) -> i64 {
        let size = self.extensions.get("SIZE").and_then(|s| s.parse().ok());
        size.unwrap_or(0).max(0)
    }

    async fn send(
        &mut self,
        from: &str,
        to: &[String],
        msg: &[u8],
    ) -> std::result::Result<(), Failed> {
        let mut mail = format!("MAIL FROM:<{from}>");
        if self.extensions.contains_key("8BITMIME") {
            mail.push_str(" BODY=8BITMIME");
        }
        if !from.is_ascii() || !to.iter().all(|a| a.is_ascii()) {
            if !self.extensions.contains_key("SMTPUTF8") {
                return Err(broken("the server does not support SMTPUTF8").into());
            }
            mail.push_str(" SMTPUTF8");
        }
        self.command(&mail).await?.expect("250")?;
        for address in to {
            let asked = self.command(&format!("RCPT TO:<{address}>")).await?;
            asked.expect("25")?;
        }
        self.command("DATA").await?.expect("354")?;
        self.data(msg).await?;
        self.reply().await?.expect("250").map(drop)
    }

    /// Writes a message: every line ends with CRLF, a dot at its start is
    /// doubled, and a line with one dot says that this was all.
    async fn data(&mut self, msg: &[u8]) -> io::Result<()> {
        let mut out = Vec::new();
        for line in msg.split_inclusive(|b| *b == b'\n') {
            if line[0] == b'.' {
                out.push(b'.');
            }
            let text = line.strip_suffix(b"\n").unwrap_or(line);
            out.extend(text.strip_suffix(b"\r").unwrap_or(text));
            out.extend(b"\r\n");
            if out.len() > CHUNK {
                self.wire.write(&out).await?;
                out.clear();
            }
        }
        out.extend(b".\r\n");
        self.wire.write(&out).await
    }

    /// Whatever the server says to this, the work is done.
    async fn quit(&mut self) {
        let _ = timeout(GOODBYE, self.command("QUIT")).await;
    }

    async fn command(&mut self, line: &str) -> io::Result<Reply> {
        if line.contains(['\r', '\n']) {
            return Err(broken("a command has one line"));
        }
        self.wire.write(format!("{line}\r\n").as_bytes()).await?;
        self.reply().await
    }

    /// Reads a reply: lines "250-text" up to one without the hyphen.
    async fn reply(&mut self) -> io::Result<Reply> {
        let mut text = String::new();
        loop {
            let line = self.wire.line(MAX_LINE).await?;
            let line = String::from_utf8_lossy(&line);
            let code = line
                .get(..3)
                .filter(|c| c.bytes().all(|b| b.is_ascii_digit()));
            let (Some(code), rest) = (code, line.get(3..).unwrap_or_default()) else {
                return Err(broken("this is not SMTP"));
            };
            text.push_str(rest.get(1..).unwrap_or_default());
            if !rest.starts_with('-') {
                let code = code.to_owned();
                return Ok(Reply { code, text });
            }
            text.push('\n');
            if text.len() > MAX_REPLY {
                return Err(broken("the reply of the server is too long"));
            }
        }
    }
}

impl Reply {
    /// Fails unless the code begins with `code`.
    fn expect(self, code: &str) -> std::result::Result<Reply, Failed> {
        match self.code.starts_with(code) {
            true => Ok(self),
            false => Err(Failed::Refused(self)),
        }
    }

    /// The text without the status code of RFC 2034 ("5.1.1") before each line.
    fn words(&self) -> String {
        let Some((status, text)) = self.text.split_once(' ') else {
            return self.text.clone();
        };
        let numbers: Vec<_> = status.split('.').map(str::parse::<u16>).collect();
        match numbers[..] {
            [Ok(_), Ok(_), Ok(_)] => text.replace(&format!("\n{status} "), "\n"),
            _ => self.text.clone(),
        }
    }
}

impl Failed {
    /// The server's own words, never more.
    fn words(&self) -> String {
        match self {
            Failed::Refused(reply) => reply.words(),
            Failed::Broken(_) => "connection failed".into(),
        }
    }
}

impl From<io::Error> for Failed {
    fn from(e: io::Error) -> Self {
        Failed::Broken(e)
    }
}

/// What went wrong while sending. Only a refusal says that nothing left.
impl From<Failed> for Error {
    fn from(e: Failed) -> Self {
        match e {
            Failed::Refused(reply) => refusal(
                Kind::Precondition,
                format!(
                    "the SMTP server refused the message: {} {}",
                    reply.code,
                    reply.words()
                ),
            ),
            Failed::Broken(e) => e.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::wire::script;

    const HELLO: &str = "250-mx.example.org\r\n250-SIZE 1000\r\n250-8BITMIME\r\n250 AUTH PLAIN\r\n";

    /// Sends a message to a server that answers these steps.
    async fn send(steps: &[(&str, &str)], msg: &str) -> (Result<()>, String) {
        let before = [("", "220-hi\r\n220 there\r\n"), ("EHLO me\r\n", HELLO)];
        let (wire, server) = script::play(&[&before, steps].concat());
        let mut s = Session {
            wire,
            extensions: HashMap::new(),
        };
        let to = ["a@example.org".to_owned(), "b@example.org".to_owned()];
        let sent = async {
            s.greeting().await?;
            s.hello("me").await?;
            assert_eq!(s.max_message(), 1000);
            s.send("me@example.org", &to, msg.as_bytes()).await
        };
        let sent = sent.await.map_err(Error::from);
        drop(s);
        (sent, server.await.unwrap())
    }

    #[tokio::test]
    async fn a_message_goes_out_whole() {
        let steps = [
            ("> BODY=8BITMIME\r\n", "250 2.1.0 ok\r\n"),
            ("RCPT TO:<a@example.org>\r\n", "250 ok\r\n"),
            ("RCPT TO:<b@example.org>\r\n", "251 ok\r\n"),
            ("DATA\r\n", "354 go\r\n"),
            ("\r\n.\r\n", "250 ok\r\n"),
        ];
        let (sent, heard) = send(&steps, "A: b\r\n\r\n.\n..x\nend").await;
        sent.unwrap();
        assert!(heard.ends_with("DATA\r\nA: b\r\n\r\n..\r\n...x\r\nend\r\n.\r\n"));
    }

    #[tokio::test]
    async fn only_a_refusal_says_that_nothing_left() {
        let mut steps = vec![
            ("8BITMIME\r\n", "250 ok\r\n"),
            (
                "a@example.org>\r\n",
                "550-5.1.1 No such user\r\n550 5.1.1 here\r\n",
            ),
        ];
        let (sent, _) = send(&steps, "x").await;
        let e = sent.unwrap_err();
        assert!(e.is(Kind::Precondition));
        let words = "the SMTP server refused the message: 550 No such user\nhere";
        assert_eq!(e.to_string(), words);

        steps[1].1 = "250 ok\r\n";
        steps.extend([
            ("b@example.org>\r\n", "250 ok\r\n"),
            ("DATA\r\n", "354 go\r\n"),
        ]);
        let (sent, _) = send(&[&steps[..], &[("\r\n.\r\n", "")]].concat(), "x").await;
        assert_eq!(sent.unwrap_err().kind(), None, "the answer is lost");
        let (sent, _) = send(
            &[&steps[..], &[("\r\n.\r\n", "554 spam\r\n")]].concat(),
            "x",
        )
        .await;
        assert!(sent.unwrap_err().is(Kind::Precondition));
    }

    #[tokio::test]
    async fn a_refused_login_does_not_show_the_password() {
        let secret = BASE64_STANDARD.encode("\0me\0app-password");
        let command = format!("AUTH PLAIN {secret}\r\n");
        let answer = format!("535 5.7.8 Unknown: AUTH PLAIN {secret}\r\n");
        let (wire, _server) = script::play(&[(&command, &answer)]);
        let mut s = Session {
            wire,
            extensions: HashMap::new(),
        };
        let e = s.login("me", "app-password").await.unwrap_err();
        assert_eq!(e.words(), "Unknown: AUTH PLAIN ...");
    }
}
