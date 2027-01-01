//! Passwords and random tokens: argon2id and the randomness of the system.

use std::sync::Arc;

use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use argon2::{Algorithm, Argon2, Params, Version};
use mailgate_core::kernel::Result;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

/// Hashes at most four passwords at a time, so a burst of sign-ins cannot use
/// up the memory, and never on a thread that serves requests.
#[derive(Clone)]
pub struct Passwords(Arc<Semaphore>);

impl Default for Passwords {
    fn default() -> Self {
        Passwords(Arc::new(Semaphore::new(4)))
    }
}

/// The minimum OWASP recommends for argon2id: 19 MiB, 2 passes, 1 thread.
fn argon() -> Argon2<'static> {
    let params = Params::new(19 * 1024, 2, 1, Some(32)).expect("constant parameters");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

/// Random bytes. A system without randomness can do nothing safely.
pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the randomness of the system");
    bytes
}

/// A token or a first password: 26 characters of base32, which are 130 random
/// bits.
pub fn random_text() -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let letter = |b: u8| char::from(ALPHABET[usize::from(b % 32)]);
    random::<26>().into_iter().map(letter).collect()
}

/// The token is random, so a fast hash is enough.
pub fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token).to_vec()
}

impl Passwords {
    /// Returns the hash in PHC string format.
    pub async fn hash(&self, password: &str) -> Result<String> {
        let password = password.to_owned();
        let hash = self.run(move || argon().hash_password(password.as_bytes()));
        Ok(hash.await??.to_string())
    }

    /// Checks a password with the parameters stored in the hash.
    pub async fn verify(&self, hash: &str, password: &str) -> Result<bool> {
        let (hash, password) = (hash.to_owned(), password.to_owned());
        self.run(move || {
            PasswordHash::new(&hash)
                .is_ok_and(|h| argon().verify_password(password.as_bytes(), &h).is_ok())
        })
        .await
    }

    /// The slot goes along, for the work goes on when nobody waits any more.
    async fn run<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
        let slot = self.0.clone().acquire_owned().await?;
        let done = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            work()
        });
        Ok(done.await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RIGHT: &str = "correct horse battery";

    #[tokio::test]
    async fn only_the_right_password_passes() {
        let s = Passwords::default();
        let hash = s.hash(RIGHT).await.unwrap();
        assert!(hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert_eq!(hash.len(), 97);
        assert_ne!(hash, s.hash(RIGHT).await.unwrap());
        // Made by the first version of this service, in Go.
        let first = "$argon2id$v=19$m=19456,t=2,p=1$1JZimbyNsOyBRWey3NhX2Q$q0tRon/JvG8FIFcXU8ifMESbgMGZaX88H78CQtQqmrI";
        for (hash, password, passes) in [
            (hash.as_str(), RIGHT, true),
            (&hash, "wrong", false),
            (first, RIGHT, true),
            (first, "wrong", false),
            ("", "", false),
            ("x", "", false),
            (
                "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHRzYWx0c2FsdA$",
                "",
                false,
            ),
            ("$argon2id$v=19$m=a$b$c$d", "", false),
        ] {
            let got = s.verify(hash, password).await.unwrap();
            assert_eq!(got, passes, "{password:?} for {hash:?}");
        }
    }

    #[test]
    fn tokens() {
        let token = random_text();
        assert_eq!(token.len(), 26);
        let base32 = |c: char| c.is_ascii_uppercase() || ('2'..='7').contains(&c);
        assert!(token.chars().all(base32), "{token}");
        assert_ne!(token, random_text());
        // As the first version hashed it, or nobody stays signed in.
        let hash: String = (hash_token("token").iter())
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            hash,
            "3c469e9d6c5875d37a43f353d4f88e61fcf812c66eee3457465a40b0da4153e0"
        );
    }
}
