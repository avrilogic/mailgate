//! Delivers notifications through the browsers' push services: encrypted so
//! that only the one browser reads them (RFC 8291, with the coding `aes128gcm`
//! of RFC 8188), and signed with the key of this server (VAPID, RFC 8292).

use std::time::Duration;

use aws_lc_rs::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::agreement::{ECDH_P256, PrivateKey, UnparsedPublicKey, agree};
use aws_lc_rs::encoding::{AsBigEndian, EcPrivateKeyBin};
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use aws_lc_rs::{hmac, rand};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mailgate_core::kernel::{Error, Kind, Result, Time, async_trait, fault, refusal};
use mailgate_core::push::{Delivery, Message, Sender, Subscription};
use reqwest::{StatusCode, Url, header};
use serde_json::json;

use crate::httpx::failed;

const PATIENCE: Duration = Duration::from_secs(10);
/// How long a push service keeps a message for a device that is off: a day.
const TTL: u32 = 24 * 3600;
/// Every message has this size, the most that each push service takes: its
/// length says nothing about it.
const SIZE: usize = 4096;
/// The salt, the size of a record, and the key it was encrypted with.
const HEAD: usize = 16 + 4 + 1 + 65;
/// The tag of the cipher.
const TAG: usize = 16;

/// Sends with the key pair of this server.
pub struct WebPush {
    key: EcdsaKeyPair,
    public: String,
    /// Who the push services can contact.
    subject: String,
    http: reqwest::Client,
}

fn encode(bytes: impl AsRef<[u8]>) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Reads each of the ways to write base64.
fn decode(text: &str) -> Result<Vec<u8>> {
    let text = text.trim_end_matches('=');
    Ok(URL_SAFE_NO_PAD.decode(text.replace('+', "-").replace('/', "_"))?)
}

/// Makes a new key pair, as [`WebPush::new`] reads it.
pub fn generate() -> Result<String> {
    let key = PrivateKey::generate(&ECDH_P256)?;
    let private: EcPrivateKeyBin = key.as_be_bytes()?;
    let public = key.compute_public_key()?;
    Ok(format!(
        "{}\n{}\n",
        encode(private.as_ref()),
        encode(public)
    ))
}

impl WebPush {
    /// `keys` are the private and the public one, separated by white space or a
    /// comma (env files). `subject` is a mailto: or https: address of the
    /// operator. The addresses to call come from browsers, so `http` must not
    /// reach into the operator's own network.
    pub fn new(keys: &str, subject: &str, http: reqwest::Client) -> Result<WebPush> {
        let keys = keys.trim().trim_matches(['"', '\'']);
        let keys = keys.split([',', ' ', '\n', '\r', '\t']);
        let keys: Vec<&str> = keys.filter(|k| !k.is_empty()).collect();
        let [private, public] = keys[..] else {
            return Err(refusal(
                Kind::Invalid,
                "the VAPID key file must hold the private and the public key, separated by white space or a comma; make it with `mailgate vapid-keys`",
            ));
        };
        let kind = &ECDSA_P256_SHA256_FIXED_SIGNING;
        let pair = decode(private).and_then(|private| {
            let public = decode(public)?;
            Ok(EcdsaKeyPair::from_private_key_and_public_key(
                kind, &private, &public,
            )?)
        });
        let wrong = |_| {
            refusal(
                Kind::Invalid,
                "the VAPID keys are not the private and the public key of one pair",
            )
        };
        Ok(WebPush {
            key: pair.map_err(wrong)?,
            public: public.to_owned(),
            subject: match subject.starts_with("https:") || subject.starts_with("mailto:") {
                true => subject.to_owned(),
                false => format!("mailto:{subject}"),
            },
            http,
        })
    }

    /// Says to the push service at this address who sends.
    fn authorization(&self, url: &Url, now: Time) -> Result<String> {
        let claims = json!({
            "aud": url.origin().ascii_serialization(),
            "exp": (now + Duration::from_secs(12 * 3600)).unix_timestamp(),
            "sub": self.subject,
        });
        let head = encode(r#"{"typ":"JWT","alg":"ES256"}"#);
        let said = format!("{head}.{}", encode(claims.to_string()));
        let signature = self.key.sign(&rand::SystemRandom::new(), said.as_bytes())?;
        let key = encode(self.key.public_key());
        Ok(format!("vapid t={said}.{}, k={key}", encode(signature)))
    }
}

#[async_trait]
impl Sender for WebPush {
    fn public_key(&self) -> &str {
        &self.public
    }

    async fn send(&self, s: &Subscription, m: &Message) -> Result<Delivery> {
        let url = Url::parse(&s.endpoint)?;
        let mut call = self
            .http
            .post(url.clone())
            .timeout(PATIENCE)
            .header(
                header::AUTHORIZATION,
                self.authorization(&url, Time::now_utc())?,
            )
            .header(header::CONTENT_ENCODING, "aes128gcm")
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header("ttl", TTL)
            .header("urgency", "high");
        let topic = topic(&m.tag);
        if !topic.is_empty() {
            call = call.header("topic", topic);
        }
        let res = call.body(seal(&text(m), s)?).send().await.map_err(failed)?;
        match res.status() {
            StatusCode::NOT_FOUND | StatusCode::GONE => Ok(Delivery::Gone),
            status if status.as_u16() >= 300 => {
                Err(fault(format!("push service answered {}", status.as_u16())))
            }
            _ => Ok(Delivery::Taken),
        }
    }
}

/// The message as the service worker of the web app reads it. What is empty is
/// left out.
fn text(m: &Message) -> Vec<u8> {
    let mut text = json!({"title": m.title, "body": m.body, "url": m.url});
    if !m.tag.is_empty() {
        text["tag"] = json!(m.tag);
    }
    if let Some((id, version)) = m.draft {
        text["draft_id"] = json!(id);
        text["version"] = json!(version);
    }
    text.to_string().into_bytes()
}

/// A message replaces an older one with the same topic that was not delivered
/// yet; at most 32 URL-safe characters.
fn topic(tag: &str) -> String {
    let safe = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    tag.chars().filter(safe).take(32).collect()
}

/// Encrypts for one browser.
fn seal(text: &[u8], s: &Subscription) -> Result<Vec<u8>> {
    // 2 marks the end, and what follows only fills it up.
    let mut record = [text, &[2]].concat();
    let most = SIZE - HEAD - TAG;
    if record.len() > most {
        return Err(fault("this notification is too long"));
    }
    record.resize(most, 0);
    let mut salt = [0; 16];
    rand::fill(&mut salt)?;
    seal_with(record, s, &PrivateKey::generate(&ECDH_P256)?, salt)
}

/// A key and a salt are good for one message.
fn seal_with(
    mut record: Vec<u8>,
    s: &Subscription,
    ours: &PrivateKey,
    salt: [u8; 16],
) -> Result<Vec<u8>> {
    let (theirs, auth) = (decode(&s.p256dh)?, decode(&s.auth)?);
    let to = UnparsedPublicKey::new(&ECDH_P256, &theirs);
    let no = || fault("the browser's key is no key");
    let shared = agree(ours, to, no(), |both| Ok::<_, Error>(hmac(&auth, both)))?;

    let ours = ours.compute_public_key()?;
    let info = [b"WebPush: info\0", &*theirs, ours.as_ref()].concat();
    let root = hmac(&salt, &expand(&shared, &info));
    let key = expand(&root, b"Content-Encoding: aes128gcm\0");
    let nonce = expand(&root, b"Content-Encoding: nonce\0");

    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key[..16])?);
    let nonce = Nonce::try_assume_unique_for_key(&nonce[..12])?;
    key.seal_in_place_append_tag(nonce, Aad::empty(), &mut record)?;
    let size = (SIZE as u32).to_be_bytes();
    Ok([&salt[..], &size, &[65], ours.as_ref(), &record].concat())
}

/// The first step of HKDF (RFC 5869).
fn hmac(salt: &[u8], secret: &[u8]) -> [u8; 32] {
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, salt), secret);
    std::array::from_fn(|i| tag.as_ref()[i])
}

/// The second one. Nobody here needs more than 32 bytes, so it is one round.
fn expand(root: &[u8; 32], info: &[u8]) -> [u8; 32] {
    hmac(root, &[info, &[1]].concat())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey as Signer};
    use axum::Router;
    use axum::body::Bytes;
    use axum::http::{HeaderMap, Uri};
    use mailgate_core::kernel::Uuid;
    use serde_json::Value;

    use super::*;

    // RFC 8291, appendix A.
    const PRIVATE: &str = "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw";
    const PUBLIC: &str =
        "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8";
    const SALT: &str = "DGv6ra1nlYgDCS1FRnbzlw";
    const SEALED: &str = "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIg\
        Dll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWy\
        ouBWLVWGNWQexSgSxsj_Qulcy4a-fN";

    fn browser(endpoint: &str) -> Subscription {
        Subscription {
            id: Uuid::nil(),
            account_id: Uuid::nil(),
            endpoint: endpoint.into(),
            p256dh: "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6S\
                RpkNtoIAiw4"
                .into(),
            auth: "BTBZMqHH6r4Tts7J_aSIgg".into(),
            user_agent: String::new(),
            created_at: Time::UNIX_EPOCH,
        }
    }

    #[test]
    fn only_the_browser_reads_it() {
        let ours = PrivateKey::from_private_key(&ECDH_P256, &decode(PRIVATE).unwrap()).unwrap();
        let salt: [u8; 16] = decode(SALT).unwrap().try_into().unwrap();
        let record = b"When I grow up, I want to be a watermelon\x02";
        let sealed = seal_with(record.to_vec(), &browser(""), &ours, salt).unwrap();
        assert_eq!(encode(sealed), SEALED);

        let padded = Subscription {
            auth: "BTBZMqHH6r4Tts7J/aSIgg==".into(),
            ..browser("")
        };
        for text in [&b""[..], &[b'x'; SIZE - HEAD - TAG - 1]] {
            assert_eq!(seal(text, &padded).unwrap().len(), SIZE);
        }
        assert!(seal(&[b'x'; SIZE - HEAD - TAG], &padded).is_err());
        let wrong = Subscription {
            p256dh: "AAAA".into(),
            ..padded
        };
        assert!(seal(b"", &wrong).is_err());
    }

    #[test]
    fn what_the_service_worker_reads() {
        let mut m = Message {
            title: "Approve sending? Hello".into(),
            body: "From a to b".into(),
            url: "/drafts".into(),
            ..Message::default()
        };
        let read = |m: &Message| serde_json::from_slice::<Value>(&text(m)).unwrap();
        let short = json!({"title": m.title, "body": m.body, "url": "/drafts"});
        assert_eq!(read(&m), short);
        let id = Uuid::now_v7();
        (m.tag, m.draft) = (id.to_string(), Some((id, 3)));
        let long = json!({"title": m.title, "body": m.body, "url": "/drafts", "tag": id, "draft_id": id, "version": 3});
        assert_eq!(read(&m), long);
        assert_eq!(topic(&m.tag), id.to_string()[..32]);
        assert_eq!(topic("a b/ü_-1"), "ab_-1");
    }

    #[test]
    fn keys_of_this_server() {
        let new = |keys: &str| WebPush::new(keys, "ops@example.org", reqwest::Client::new());
        let made = generate().unwrap();
        let (private, public) = made.trim_end().split_once('\n').unwrap();
        assert_eq!((private.len(), public.len()), (43, 87));
        for keys in [
            made.clone(),
            format!("{private},{public}"),
            format!("\"{private} {public}\"\r\n"),
            format!("{private}= {public}="),
        ] {
            let push = new(&keys).unwrap_or_else(|e| panic!("{keys}: {e}"));
            assert!(push.public_key().starts_with(public));
        }
        // Kept keys give the same public one.
        assert_eq!(
            new(&format!("{PRIVATE}\n{PUBLIC}\n")).unwrap().public,
            PUBLIC
        );
        for bad in [
            private.to_owned(),
            format!("{private} {PUBLIC}"),
            "a b".into(),
        ] {
            assert!(new(&bad).err().unwrap().is(Kind::Invalid), "{bad}");
        }
        assert_eq!(new(&made).unwrap().subject, "mailto:ops@example.org");
    }

    type Got = Arc<Mutex<Vec<(HeaderMap, usize)>>>;

    #[tokio::test]
    async fn what_a_push_service_sees() {
        let got = Got::default();
        let hears = got.clone();
        // It answers with the number in the address.
        let app = Router::new().fallback(async move |at: Uri, head: HeaderMap, body: Bytes| {
            hears.lock().unwrap().push((head, body.len()));
            StatusCode::from_u16(at.path()[1..].parse().unwrap()).unwrap()
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async { axum::serve(listener, app).await });

        let subject = "https://mail.example.org";
        let push = WebPush::new(&generate().unwrap(), subject, reqwest::Client::new()).unwrap();
        let m = Message {
            tag: "0193-abc".into(),
            ..Message::default()
        };
        let send = async |status: u16| {
            let to = browser(&format!("{origin}/{status}"));
            push.send(&to, &m).await
        };
        assert_eq!(send(201).await.unwrap(), Delivery::Taken);
        let (head, length) = got.lock().unwrap()[0].clone();
        assert_eq!(length, SIZE);
        for (name, value) in [
            ("content-encoding", "aes128gcm"),
            ("ttl", "86400"),
            ("urgency", "high"),
            ("topic", "0193-abc"),
        ] {
            assert_eq!(head[name], value);
        }
        let signed = head["authorization"].to_str().unwrap();
        let (token, key) = signed.split_once(", k=").unwrap();
        let (said, signature) = token["vapid t=".len()..].rsplit_once('.').unwrap();
        assert_eq!(key, push.public_key());
        Signer::new(&ECDSA_P256_SHA256_FIXED, decode(key).unwrap())
            .verify(said.as_bytes(), &decode(signature).unwrap())
            .unwrap();
        let claims = decode(said.split_once('.').unwrap().1).unwrap();
        let claims: Value = serde_json::from_slice(&claims).unwrap();
        assert_eq!(
            (&claims["aud"], &claims["sub"]),
            (&json!(origin), &json!(subject))
        );
        let rest = claims["exp"].as_i64().unwrap() - Time::now_utc().unix_timestamp();
        assert!((43_190..=43_200).contains(&rest), "{rest}");

        for gone in [404, 410] {
            assert_eq!(send(gone).await.unwrap(), Delivery::Gone);
        }
        let e = send(429).await.unwrap_err().to_string();
        assert_eq!(e, "push service answered 429");
    }

    #[tokio::test]
    async fn the_log_does_not_say_where_a_browser_is() {
        let push = WebPush::new(&generate().unwrap(), "", reqwest::Client::new()).unwrap();
        let to = browser("http://127.0.0.1:1/secret");
        let e = push.send(&to, &Message::default()).await.unwrap_err();
        let words = e.to_string();
        assert!(
            !words.contains("secret") && words.contains("connect"),
            "{words}"
        );
    }
}
