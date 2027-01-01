//! Encrypts secrets that mailgate must be able to read again, such as the app
//! passwords of mailboxes. AES-256-GCM with a fresh nonce per value; the
//! owner's id is bound in as additional data, so a sealed value copied to
//! another row does not open.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use mailgate_core::kernel::{Kind, Result, Uuid, fault, refusal};

/// The only key so far; it leads every sealed value so that a second key can be
/// added later without guessing.
const VERSION: u8 = 1;
const NONCE: usize = 12;

/// Seals and opens.
pub struct Sealer(Aes256Gcm);

impl Sealer {
    pub fn new(key: &[u8]) -> Result<Sealer> {
        let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| {
            let long = key.len();
            refusal(
                Kind::Invalid,
                format!("the secret key must be 32 bytes, not {long}"),
            )
        })?;
        Ok(Sealer(cipher))
    }

    /// Takes the raw 32 bytes of a key file, or them in base64
    /// (`head -c 32 /dev/urandom | base64`) when given as a variable.
    pub fn from_setting(raw: &[u8], from_file: bool) -> Result<Sealer> {
        if from_file {
            return Sealer::new(raw);
        }
        let key = STANDARD.decode(raw.trim_ascii());
        Sealer::new(&key.map_err(|_| refusal(Kind::Invalid, "the secret key must be base64"))?)
    }

    pub fn seal(&self, owner: Uuid, secret: &str) -> Result<Vec<u8>> {
        let mut nonce = [0; NONCE];
        getrandom::fill(&mut nonce)?;
        let payload = Payload {
            msg: secret.as_bytes(),
            aad: owner.as_bytes(),
        };
        let sealed = self.0.encrypt(&Nonce::from(nonce), payload);
        let sealed = sealed.map_err(|_| fault("sealing failed"))?;
        Ok([&[VERSION], &nonce[..], &sealed].concat())
    }

    pub fn open(&self, owner: Uuid, sealed: &[u8]) -> Result<String> {
        let parts = sealed.split_first().filter(|(v, _)| **v == VERSION);
        let parts = parts.and_then(|(_, rest)| rest.split_first_chunk::<NONCE>());
        let (nonce, msg) = parts.ok_or_else(|| fault("sealed value has an unknown format"))?;
        let payload = Payload {
            msg,
            aad: owner.as_bytes(),
        };
        let plain = self.0.decrypt(&Nonce::from(*nonce), payload);
        let plain = plain.map_err(|_| fault("sealed value does not open with this key"))?;
        Ok(String::from_utf8(plain)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seals_and_opens() {
        let sealer = Sealer::new(&[7; 32]).unwrap();
        let (owner, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let mut one = sealer.seal(owner, "app password").unwrap();
        let two = sealer.seal(owner, "app password").unwrap();
        assert_ne!(one, two, "two seals of the same value must differ");
        assert_eq!(sealer.open(owner, &one).unwrap(), "app password");
        assert!(sealer.open(other, &one).is_err(), "another owner");
        assert!(Sealer::new(&[8; 32]).unwrap().open(owner, &two).is_err());
        *one.last_mut().unwrap() ^= 1;
        assert!(sealer.open(owner, &one).is_err(), "a changed value");
        assert!(sealer.open(owner, &[]).is_err());
        assert!(Sealer::new(b"short").is_err());
    }

    /// Values of the first version of this service, in Go, still open.
    #[test]
    fn opens_what_is_there() {
        let key = STANDARD.encode([7; 32]);
        let sealer = Sealer::from_setting(format!("{key}\n").as_bytes(), false).unwrap();
        let sealed = STANDARD.decode(GO).unwrap();
        let owner = Uuid::parse_str("019a0000-0000-7000-8000-000000000001").unwrap();
        assert_eq!(sealer.open(owner, &sealed).unwrap(), "app password");
    }

    const GO: &str = "AePk+XIAm+DYDXjLK2ouWLRKOV2UBtEg9bbznQUzfdzDP0xjW0/9Ed4=";
}
