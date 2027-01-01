//! What every client of an HTTP service shares.

use mailgate_core::kernel::{Error, Result, fault};

/// An error for the log: with what lies behind it, for "error sending request"
/// alone helps nobody, and without the address, which may be a secret.
pub fn failed(e: reqwest::Error) -> Error {
    let e = e.without_url();
    let first: Option<&dyn std::error::Error> = Some(&e);
    let all = std::iter::successors(first, |e| e.source());
    let all: Vec<String> = all.map(ToString::to_string).collect();
    fault(all.join(": "))
}

/// Reads an answer of at most so many bytes.
pub async fn read(mut res: reqwest::Response, most: usize) -> Result<Vec<u8>> {
    let mut all = Vec::new();
    while let Some(part) = res.chunk().await.map_err(failed)? {
        if all.len() + part.len() > most {
            return Err(fault(format!("the answer has more than {most} bytes")));
        }
        all.extend_from_slice(&part);
    }
    Ok(all)
}
