//! Texts the operator writes as Markdown files in a folder: imprint, privacy
//! policy, terms. Every installation has its own, so they are configuration,
//! not code. There are no rules here, only a use case and its port.

use std::sync::Arc;

use crate::kernel::{Error, Kind, Result, async_trait, refusal};

/// One text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub slug: String,
    pub title: String,
    /// Rendered from the operator's Markdown; the operator is trusted, raw
    /// HTML in it is still dropped. Empty in a list.
    pub html: String,
}

/// Reads the folder.
#[async_trait]
pub trait Source: Send + Sync {
    /// The pages without their text, in the operator's order.
    async fn list(&self) -> Result<Vec<Page>>;
    async fn get(&self, slug: &str) -> Result<Page>;
}

/// Lists and returns pages to anybody, signed in or not.
#[derive(Clone, Default)]
pub struct Service {
    /// None if the operator has no folder.
    pub source: Option<Arc<dyn Source>>,
}

/// Whether a page can have this name.
pub fn is_slug(s: &str) -> bool {
    let word = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    s.len() <= 41 && s.bytes().next().is_some_and(word) && s.bytes().all(|b| word(b) || b == b'-')
}

/// Says that there is no such page.
pub fn no_page(slug: &str) -> Error {
    refusal(Kind::NotFound, format!("there is no page {slug:?}"))
}

impl Service {
    /// The pages without their text, for links.
    pub async fn list(&self) -> Result<Vec<Page>> {
        match &self.source {
            Some(source) => source.list().await,
            None => Ok(Vec::new()),
        }
    }

    /// One page.
    pub async fn get(&self, slug: &str) -> Result<Page> {
        match &self.source {
            Some(source) if is_slug(slug) => source.get(slug).await,
            _ => Err(no_page(slug)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        let longest = "a".repeat(41);
        for good in ["a", "imprint", "2-terms", "a-", &longest] {
            assert!(is_slug(good), "{good}");
        }
        for bad in ["", "-a", "A", "a.b", "../a", "ä", &"a".repeat(42)] {
            assert!(!is_slug(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn no_folder() {
        let s = Service::default();
        assert!(s.list().await.unwrap().is_empty());
        let e = s.get("imprint").await.unwrap_err();
        assert!(e.is(Kind::NotFound));
        assert_eq!(e.to_string(), "there is no page \"imprint\"");
    }
}
