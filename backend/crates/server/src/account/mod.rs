//! The adapters of accounts, and the cookies of signing in.

pub mod google;
pub mod pg;
pub mod rpc;

use http::{HeaderMap, header};
use mailgate_core::account::{SESSION_LENGTH, Secrets};
use mailgate_core::kernel::{Duration, Result, async_trait};

use crate::password::{Passwords, hash_token, random_text};

const SESSION: &str = "mailgate_session";

/// A cookie as the browser gets it; without a value it removes the cookie.
/// `secure` keeps it off plain HTTP.
fn cookie(name: &str, value: &str, length: Duration, secure: bool) -> String {
    let max_age = match value {
        "" => 0,
        _ => length.whole_seconds(),
    };
    let secure = if secure { "; Secure" } else { "" };
    format!("{name}={value}; Path=/; Max-Age={max_age}; HttpOnly{secure}; SameSite=Lax")
}

fn session_cookie(token: &str, secure: bool) -> String {
    cookie(SESSION, token, SESSION_LENGTH, secure)
}

/// The value of a cookie the browser sent; empty if there is none.
fn sent<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    let all = headers.get_all(header::COOKIE).iter();
    all.filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(n, v)| (n == name).then_some(v))
        .unwrap_or_default()
}

#[async_trait]
impl Secrets for Passwords {
    async fn hash_password(&self, password: &str) -> Result<String> {
        self.hash(password).await
    }

    async fn verify_password(&self, hash: &str, password: &str) -> Result<bool> {
        self.verify(hash, password).await
    }

    fn new_password(&self) -> String {
        random_text().to_lowercase()
    }

    fn new_token(&self) -> String {
        random_text()
    }

    fn hash_token(&self, token: &str) -> Vec<u8> {
        hash_token(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies() {
        assert_eq!(
            session_cookie("T", true),
            "mailgate_session=T; Path=/; Max-Age=2592000; HttpOnly; Secure; SameSite=Lax"
        );
        assert_eq!(
            session_cookie("", false),
            "mailgate_session=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax"
        );
        let mut headers = HeaderMap::new();
        headers.append(header::COOKIE, "a=1; mailgate_session=T".parse().unwrap());
        headers.append(header::COOKIE, "b=x=y".parse().unwrap());
        for (name, value) in [(SESSION, "T"), ("a", "1"), ("b", "x=y"), ("c", "")] {
            assert_eq!(sent(&headers, name), value, "{name}");
        }
    }
}
