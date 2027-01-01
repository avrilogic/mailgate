//! One connection to a mail server: lines and bytes, each within a time limit.

use std::io::{self, ErrorKind};
use std::sync::Arc;
use std::time::Duration;

use mailgate_core::kernel::{Error, Kind, Result, refusal};
use mailgate_core::mail::{Security, Server};
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::time::{Instant, timeout_at};
use tokio_rustls::TlsConnector;

use crate::netguard::Guard;

/// The least a server should move per second. With it the largest message
/// (config: 100 MB of files) is through before the draft counts as stalled
/// (`STALL_AFTER` in the core).
const SLOWEST: usize = 640 << 10;

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

pub struct Wire {
    stream: BufReader<Box<dyn Stream>>,
    limit: Duration,
    deadline: Instant,
}

impl Wire {
    /// Connects, with TLS at once if the server wants it so; `kind` is "IMAP"
    /// or "SMTP".
    pub async fn open(
        guard: &Guard,
        tls: &Arc<ClientConfig>,
        kind: &str,
        server: &Server,
        limit: Duration,
    ) -> Result<Wire> {
        let stream = guard.connect(&server.host, server.port).await?;
        let wire = Wire {
            stream: BufReader::new(Box::new(stream)),
            limit,
            deadline: Instant::now() + limit,
        };
        if server.security != Security::Tls {
            return Ok(wire);
        }
        let secured = wire.secure(tls, &server.host).await;
        secured.map_err(|e| failed("TLS", kind, server, &e.to_string()))
    }

    /// Gives the server time from now on for so many bytes.
    pub fn allow(&mut self, size: usize) {
        let moving = Duration::from_secs((size / SLOWEST) as u64);
        self.deadline = Instant::now() + self.limit + moving;
    }

    /// Goes on with TLS. What came before it was not protected, so nothing of
    /// that may be left.
    pub async fn secure(self, tls: &Arc<ClientConfig>, host: &str) -> io::Result<Wire> {
        if !self.stream.buffer().is_empty() {
            return Err(broken("the server spoke before TLS was on"));
        }
        let name = ServerName::try_from(host.to_owned()).map_err(io::Error::other)?;
        let plain = self.stream.into_inner();
        let connector = TlsConnector::from(tls.clone());
        let stream = within(self.deadline, connector.connect(name, plain)).await?;
        Ok(Wire {
            stream: BufReader::new(Box::new(stream)),
            ..self
        })
    }

    /// Reads a line of at most so many bytes, and returns it without its end.
    pub async fn line(&mut self, most: usize) -> io::Result<Vec<u8>> {
        let mut line = Vec::new();
        let mut limited = (&mut self.stream).take(most as u64);
        within(self.deadline, limited.read_until(b'\n', &mut line)).await?;
        if line.pop() != Some(b'\n') {
            return Err(match line.len() + 1 >= most {
                true => broken("a line of the server is too long"),
                false => ErrorKind::UnexpectedEof.into(),
            });
        }
        line.pop_if(|last| *last == b'\r');
        Ok(line)
    }

    pub async fn bytes(&mut self, size: usize) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut limited = (&mut self.stream).take(size as u64);
        within(self.deadline, limited.read_to_end(&mut bytes)).await?;
        match bytes.len() == size {
            true => Ok(bytes),
            false => Err(ErrorKind::UnexpectedEof.into()),
        }
    }

    pub async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        within(self.deadline, async {
            self.stream.write_all(bytes).await?;
            self.stream.flush().await
        })
        .await
    }
}

/// A server that does not keep to its protocol.
pub fn broken(why: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, why)
}

/// The refusal when a server cannot do TLS, `how` being "TLS" or "STARTTLS".
pub fn failed(how: &str, kind: &str, server: &Server, why: &str) -> Error {
    let Server { host, port, .. } = server;
    refusal(
        Kind::Precondition,
        format!(
            "{how} with the {kind} server {host}:{port} failed: {why}; check port and security"
        ),
    )
}

async fn within<T>(deadline: Instant, work: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    let done = timeout_at(deadline, work).await;
    done.unwrap_or_else(|_| Err(io::Error::new(ErrorKind::TimedOut, "i/o timeout")))
}

#[cfg(test)]
pub mod script {
    use tokio::task::JoinHandle;

    use super::*;

    /// Plays a server: in each step it waits for the end of a text and sends
    /// its answer. After the last one it hangs up and tells all it has heard.
    pub fn play(steps: &[(&str, &str)]) -> (Wire, JoinHandle<String>) {
        let (ours, mut theirs) = tokio::io::duplex(100);
        let own = |(a, b): &(&str, &str)| (a.to_string(), b.to_string());
        let steps: Vec<(String, String)> = steps.iter().map(own).collect();
        let server = tokio::spawn(async move {
            let (mut heard, mut done) = (String::new(), 0);
            for (wanted, answer) in steps {
                while !heard[done..].ends_with(&wanted) {
                    let mut some = [0; 1000];
                    let n = theirs.read(&mut some).await.unwrap();
                    assert!(n > 0, "waited for {wanted:?}, heard {heard:?}");
                    heard.push_str(std::str::from_utf8(&some[..n]).unwrap());
                }
                done = heard.len();
                theirs.write_all(answer.as_bytes()).await.unwrap();
            }
            heard
        });
        let wire = Wire {
            stream: BufReader::new(Box::new(ours)),
            limit: Duration::from_secs(5),
            deadline: Instant::now() + Duration::from_secs(5),
        };
        (wire, server)
    }
}
