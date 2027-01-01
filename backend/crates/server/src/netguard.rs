//! Connects to mail servers that users typed in. It allows only the operator's
//! ports and, unless the operator allows it, no address in a private, loopback
//! or link-local network: a user must not reach the operator's own network
//! through mailgate.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::select_ok;
use mailgate_core::kernel::{Kind, Result, refusal};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{Proxy, Url, redirect};
use rustls::{ClientConfig, RootCertStore};
use tokio::net::{TcpStream, lookup_host};
use tokio::time::{sleep, timeout};

const CONNECT: Duration = Duration::from_secs(15);
/// How long one address has before the next one is tried as well.
const AHEAD: Duration = Duration::from_millis(300);
/// The most one HTTP lookup may take.
const LOOKUP: Duration = Duration::from_secs(5);
const MAX_REDIRECTS: usize = 3;
/// A host that no lookup finds.
const NOWHERE: &str = "private-address.invalid";

/// The rules of the operator.
#[derive(Clone, Default)]
pub struct Guard {
    pub ports: Vec<u16>,
    pub allow_private: bool,
}

impl Guard {
    /// Connects to `host`. The addresses are checked after the DNS answer and
    /// used as they are, so a name cannot point somewhere else in between.
    pub async fn connect(&self, host: &str, port: i32) -> Result<TcpStream> {
        let Some(&known) = self.ports.iter().find(|p| i32::from(**p) == port) else {
            let allowed: Vec<String> = self.ports.iter().map(u16::to_string).collect();
            let allowed = allowed.join(" ");
            return Err(refusal(
                Kind::Invalid,
                format!(
                    "port {port} is not allowed for mail servers here; allowed are [{allowed}]"
                ),
            ));
        };
        let unreachable = |why: String| {
            let msg = format!("could not reach {host}:{port}: {why}");
            refusal(Kind::Precondition, msg)
        };
        let opening = async {
            let found = resolve(host, known).await.map_err(unreachable)?;
            let tries = self.allowed(found)?.into_iter().zip(0..).map(|(to, n)| {
                Box::pin(async move {
                    sleep(AHEAD * n).await;
                    TcpStream::connect(to).await
                })
            });
            let (stream, _) = select_ok(tries).await.map_err(|e| unreachable(cause(&e)))?;
            stream.set_nodelay(true)?;
            Ok(stream)
        };
        timeout(CONNECT, opening)
            .await
            .unwrap_or_else(|_| Err(unreachable("i/o timeout".into())))
    }

    /// The addresses mailgate may connect to; a refusal if there is none.
    fn allowed(&self, found: Vec<SocketAddr>) -> Result<Vec<SocketAddr>> {
        let (allowed, refused): (Vec<_>, Vec<_>) = found
            .into_iter()
            .partition(|a| self.allow_private || !private(a.ip()));
        match refused.first() {
            Some(a) if allowed.is_empty() => Err(refusal(
                Kind::Invalid,
                format!(
                    "the mail server resolves to {}, a private address; mailgate does not connect there",
                    a.ip().to_canonical()
                ),
            )),
            _ => Ok(allowed),
        }
    }

    /// A client for lookups at addresses users influence: it refuses private
    /// addresses like `connect`, on any port, follows a redirect only on the
    /// same host, and uses no proxy of the environment.
    pub fn http(&self) -> reqwest::Client {
        // The resolver does not see a host written as an IP address. Only the
        // choice of a proxy does, so such a host gets one that leads nowhere.
        let allow_private = self.allow_private;
        let literal = Proxy::custom(move |url: &Url| {
            let host = url.host_str()?.trim_matches(['[', ']']);
            let refused = !allow_private && host.parse().is_ok_and(private);
            refused.then(|| format!("http://{NOWHERE}"))
        });
        let same_host = redirect::Policy::custom(|next| {
            let (first, to) = (&next.previous()[0], next.url());
            let same = (first.host(), first.port()) == (to.host(), to.port());
            if same && to.scheme() == "https" && next.previous().len() <= MAX_REDIRECTS {
                next.follow()
            } else {
                next.stop()
            }
        });
        reqwest::Client::builder()
            .user_agent("mailgate")
            .timeout(LOOKUP)
            .proxy(literal)
            .redirect(same_host)
            .dns_resolver(self.clone())
            .build()
            .expect("the settings are fixed")
    }
}

impl Resolve for Guard {
    fn resolve(&self, name: Name) -> Resolving {
        let guard = self.clone();
        Box::pin(async move {
            if name.as_str() == NOWHERE {
                return Err("the host is a private address".into());
            }
            let found = resolve(name.as_str(), 0).await?;
            let allowed = guard.allowed(found).map_err(|e| e.to_string())?;
            Ok(Box::new(allowed.into_iter()) as Addrs)
        })
    }
}

async fn resolve(host: &str, port: u16) -> std::result::Result<Vec<SocketAddr>, String> {
    match lookup_host((host, port)).await {
        Ok(found) => Ok(found.collect()),
        Err(e) => Err(format!("lookup {host}: {e}")),
    }
}

/// Says why a connection failed, without the numbers of the system.
fn cause(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::ConnectionRefused => "connect: connection refused".into(),
        io::ErrorKind::TimedOut => "i/o timeout".into(),
        _ => e.to_string(),
    }
}

fn private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let shared = ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64; // 100.64.0.0/10
            shared
                || ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_multicast()
        }
        IpAddr::V6(ip) => {
            ip.is_unique_local()
                || ip.is_loopback()
                || ip.is_unicast_link_local()
                || ip.is_unspecified()
                || ip.is_multicast()
        }
    }
}

/// TLS with the certificates the system trusts, or those of `SSL_CERT_FILE`.
pub fn tls_roots() -> Arc<ClientConfig> {
    let found = rustls_native_certs::load_native_certs();
    for e in &found.errors {
        tracing::warn!("root certificates: {e}");
    }
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(found.certs);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("aws-lc-rs speaks TLS 1.2 and 1.3")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn refuses_other_ports_and_private_addresses() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut guard = Guard {
            ports: vec![993, port],
            allow_private: false,
        };
        let refused = async |guard: &Guard, port: i32, kind, words: &str| {
            let e = guard.connect("127.0.0.1", port).await.unwrap_err();
            assert!(e.is(kind));
            assert_eq!(e.to_string(), words);
        };
        let here = i32::from(port);
        let words = "the mail server resolves to 127.0.0.1, a private address; mailgate does not connect there";
        refused(&guard, here, Kind::Invalid, words).await;
        let words =
            format!("port 25 is not allowed for mail servers here; allowed are [993 {port}]");
        refused(&guard, 25, Kind::Invalid, &words).await;

        guard.allow_private = true;
        guard.connect("127.0.0.1", here).await.unwrap();
        drop(listener);
        let words = format!("could not reach 127.0.0.1:{port}: connect: connection refused");
        refused(&guard, here, Kind::Precondition, &words).await;
    }

    #[test]
    fn private_addresses() {
        let refused = "10.1.2.3 172.16.0.1 192.168.1.1 127.0.0.1 169.254.1.1 0.0.0.0 224.0.0.1 \
            100.64.0.1 100.127.255.255 ::1 :: fd00::1 fe80::1 ff02::1 ::ffff:10.1.2.3";
        for ip in refused.split_whitespace() {
            assert!(private(ip.parse().unwrap()), "{ip}");
        }
        for ip in "9.9.9.9 100.128.0.1 172.32.0.1 2620:fe::fe ::ffff:9.9.9.9".split(' ') {
            assert!(!private(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn lookups_refuse_private_addresses() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { while listener.accept().await.is_ok() {} });
        let strict = Guard::default().http();
        for host in ["127.0.0.1", "localhost", "[::ffff:127.0.0.1]", "2130706433"] {
            for scheme in ["http", "https"] {
                let url = format!("{scheme}://{host}:{port}/");
                let e = strict.get(&url).send().await.unwrap_err();
                assert!(format!("{e:?}").contains("private address"), "{url}: {e:?}");
            }
        }
        let open = Guard {
            allow_private: true,
            ..Guard::default()
        };
        let url = format!("http://127.0.0.1:{port}/");
        let e = open.http().get(url).send().await.unwrap_err();
        assert!(!format!("{e:?}").contains("private address"), "{e:?}");
    }
}
