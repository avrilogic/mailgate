//! Finds the server settings for an e-mail address the way Thunderbird does:
//! the domain's own configuration file, then Mozilla's database of providers
//! (ISPDB), then the provider behind the domain's MX record.

use hickory_resolver::TokioResolver;
use hickory_resolver::proto::rr::RData;
use mailgate_core::kernel::{Result, async_trait};
use mailgate_core::mail::{Discovery, Security, Server, Suggestion};
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::Event;
use quick_xml::reader::Reader;

const ISPDB: &str = "https://autoconfig.thunderbird.net/v1.1/";
const MAX_FILE: usize = 1 << 20;

pub struct Lookup {
    http: reqwest::Client,
    ispdb: String,
    ports: Vec<u16>,
}

impl Lookup {
    /// Settings with other ports than these are skipped; none means any port.
    /// `http` keeps the lookups away from private addresses (`Guard::http`).
    pub fn new(ports: Vec<u16>, http: reqwest::Client) -> Self {
        Self {
            http,
            ispdb: ISPDB.into(),
            ports,
        }
    }

    /// `mail_host` finds the mail server of a domain.
    async fn find<F>(&self, address: &str, mail_host: impl Fn(String) -> F) -> Option<Suggestion>
    where
        F: Future<Output = Option<String>>,
    {
        let (_, domain) = address.split_once('@').filter(|(_, d)| !d.is_empty())?;
        let own =
            format!("https://autoconfig.{domain}/mail/config-v1.1.xml?emailaddress={address}");
        let known = format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml");
        let listed = format!("{}{domain}", self.ispdb);
        for (source, url) in [
            ("autoconfig", own),
            ("autoconfig", known),
            ("ispdb", listed),
        ] {
            if let Some(found) = self.fetch(source, &url, address).await {
                return Some(found);
            }
        }
        let host = mail_host(domain.to_owned()).await?;
        let provider = psl::domain_str(&host).filter(|p| *p != domain)?;
        let url = format!("{}{provider}", self.ispdb);
        self.fetch("mx", &url, address).await
    }

    async fn fetch(&self, source: &str, url: &str, address: &str) -> Option<Suggestion> {
        let mut answer = self.http.get(url).send().await.ok()?;
        if answer.status() != 200 {
            return None;
        }
        let mut file = Vec::new();
        while let Some(chunk) = answer.chunk().await.ok()? {
            file.extend(chunk);
            if file.len() > MAX_FILE {
                return None;
            }
        }
        let config = Config::read(std::str::from_utf8(&file).ok()?)?;
        let (imap, username) = self.pick(&config, "incomingServer", "imap", address)?;
        let (smtp, _) = self.pick(&config, "outgoingServer", "smtp", address)?;
        Some(Suggestion {
            found: true,
            source: source.into(),
            provider: config.provider,
            username,
            imap,
            smtp,
        })
    }

    /// The first usable server of a kind, and its user name.
    fn pick(&self, c: &Config, way: &str, kind: &str, address: &str) -> Option<(Server, String)> {
        let (local, domain) = address.split_once('@')?;
        let fill = |s: &str| {
            s.replace("%EMAILADDRESS%", address)
                .replace("%EMAILLOCALPART%", local)
                .replace("%EMAILDOMAIN%", domain)
        };
        let mut fitting = c.offers.iter().filter(|o| o.way == way && o.kind == kind);
        fitting.find_map(|o| {
            let server = Server {
                host: fill(&o.host).to_lowercase(),
                port: o.port.into(),
                security: self.security(o)?,
            };
            Some((server, fill(&o.username)))
        })
    }

    /// None unless the server is encrypted, on an allowed port and takes a
    /// password.
    fn security(&self, o: &Offer) -> Option<Security> {
        let port = self.ports.is_empty() || self.ports.contains(&o.port);
        let password = ["password-cleartext", "password-encrypted", "plain"];
        let login = o.logins.is_empty() || o.logins.iter().any(|l| password.contains(&l.as_str()));
        if o.host.is_empty() || !port || !login {
            return None;
        }
        match o.socket.to_ascii_uppercase().as_str() {
            "SSL" => Some(Security::Tls),
            "STARTTLS" => Some(Security::StartTls),
            _ => None,
        }
    }
}

#[async_trait]
impl Discovery for Lookup {
    /// Finding nothing is no error.
    async fn suggest(&self, address: &str) -> Result<Suggestion> {
        Ok(self.find(address, mx).await.unwrap_or_default())
    }
}

/// The host the mail of a domain goes to first.
async fn mx(domain: String) -> Option<String> {
    let resolver = TokioResolver::builder_tokio().ok()?.build().ok()?;
    let found = resolver.mx_lookup(format!("{domain}.")).await.ok()?;
    let hosts = found.answers().iter().filter_map(|r| match &r.data {
        RData::MX(mx) => Some(mx),
        _ => None,
    });
    let first = hosts.min_by_key(|mx| mx.preference)?;
    let name = first.exchange.to_string().to_lowercase();
    Some(name.trim_end_matches('.').to_owned())
}

/// What a configuration file says.
#[derive(Default)]
struct Config {
    provider: String,
    offers: Vec<Offer>,
}

#[derive(Default)]
struct Offer {
    /// "incomingServer" or "outgoingServer".
    way: String,
    /// "imap", "pop3" or "smtp".
    kind: String,
    host: String,
    port: u16,
    socket: String,
    username: String,
    logins: Vec<String>,
}

impl Config {
    fn read(xml: &str) -> Option<Config> {
        let mut config = Config::default();
        let (mut path, mut text) = (Vec::<String>::new(), String::new());
        let mut reader = Reader::from_str(xml);
        loop {
            match reader.read_event().ok()? {
                Event::Start(e) => {
                    path.push(e.local_name().as_ref().to_owned());
                    text.clear();
                    let kind = e.try_get_attribute("type").ok()?;
                    if let [_, _, way] = &path[..] {
                        config.offers.push(Offer {
                            way: way.clone(),
                            kind: kind.map_or(String::new(), |a| a.value.into_owned()),
                            ..Offer::default()
                        });
                    }
                }
                Event::Text(e) => text.push_str(&e.xml10_content()),
                Event::CData(e) => text.push_str(&e),
                Event::GeneralRef(e) => match e.resolve_char_ref().ok()? {
                    Some(c) => text.push(c),
                    None => text.push_str(resolve_predefined_entity(&e)?),
                },
                Event::End(_) => {
                    config.set(&path, text.trim());
                    path.pop();
                    text.clear();
                }
                Event::Eof => return path.is_empty().then_some(config),
                _ => {}
            }
        }
    }

    fn set(&mut self, path: &[String], value: &str) {
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        match (&path[..], self.offers.last_mut()) {
            ([_, "emailProvider", "displayName"], _) => self.provider = value.into(),
            ([_, "emailProvider", _, field], Some(offer)) => match *field {
                "hostname" => offer.host = value.into(),
                "port" => offer.port = value.parse().unwrap_or(0),
                "socketType" => offer.socket = value.into(),
                "username" => offer.username = value.into(),
                "authentication" => offer.logins.push(value.into()),
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::routing::get;
    use reqwest::dns::{Name, Resolve, Resolving};
    use tokio::net::TcpListener;

    use super::*;

    const FILE: &str = r#"<?xml version="1.0"?>
<clientConfig version="1.1"><emailProvider id="example.net">
<domain>example.net</domain><displayName>Example &amp; Mail</displayName>
<incomingServer type="pop3"><hostname>pop.example.net</hostname><port>995</port><socketType>SSL</socketType></incomingServer>
<incomingServer type="imap"><hostname>imap.example.net</hostname><port>143</port><socketType>plain</socketType></incomingServer>
<incomingServer type="imap"><hostname>imap.example.net</hostname><port>1993</port><socketType>SSL</socketType></incomingServer>
<incomingServer type="imap"><hostname>imap.example.net</hostname><port>993</port><socketType>SSL</socketType><authentication>OAuth2</authentication></incomingServer>
<incomingServer type="imap"><hostname>IMAP.%EMAILDOMAIN%</hostname><port>993</port><socketType>SSL</socketType><username>%EMAILADDRESS%</username><authentication>OAuth2</authentication><authentication>password-cleartext</authentication></incomingServer>
<outgoingServer type="smtp"><hostname>smtp.example.net</hostname><port>587</port><socketType>STARTTLS</socketType><username>%EMAILLOCALPART%</username></outgoingServer>
</emailProvider></clientConfig>"#;

    /// Keeps the test on this computer.
    struct Nobody;

    impl Resolve for Nobody {
        fn resolve(&self, _: Name) -> Resolving {
            Box::pin(async { Err("no such host".into()) })
        }
    }

    #[tokio::test]
    async fn suggests_what_the_database_has() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ispdb = format!("http://{}/v1.1/", listener.local_addr().unwrap());
        let app = Router::new().route("/v1.1/example.net", get(async || FILE));
        tokio::spawn(async move { axum::serve(listener, app).await });
        let http = reqwest::Client::builder().no_proxy().dns_resolver(Nobody);
        let lookup = Lookup {
            ispdb,
            ..Lookup::new(vec![465, 587, 993], http.build().unwrap())
        };
        let find = async |address| {
            let mail_host = async |domain: String| {
                (domain == "custom.test").then(|| "mx01.example.net".to_owned())
            };
            lookup.find(address, mail_host).await
        };

        let mut want = Suggestion {
            found: true,
            source: "ispdb".into(),
            provider: "Example & Mail".into(),
            username: "anna@example.net".into(),
            imap: Server {
                host: "imap.example.net".into(),
                port: 993,
                security: Security::Tls,
            },
            smtp: Server {
                host: "smtp.example.net".into(),
                port: 587,
                security: Security::StartTls,
            },
        };
        assert_eq!(find("anna@example.net").await.as_ref(), Some(&want));
        want.source = "mx".into();
        want.username = "anna@custom.test".into();
        want.imap.host = "imap.custom.test".into();
        assert_eq!(find("anna@custom.test").await.as_ref(), Some(&want));
        assert_eq!(find("anna@nothing.test").await, None);
        assert_eq!(find("anna").await, None);
    }

    #[test]
    fn a_cut_file_is_no_file() {
        assert!(Config::read(FILE).is_some());
        assert!(Config::read(&FILE[..FILE.len() - 20]).is_none());
    }
}
