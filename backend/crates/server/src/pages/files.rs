//! Reads pages from Markdown files in a folder. A file is `<order>-<slug>.md`
//! or `<slug>.md`; its first `# ` line is the title. The folder is read on
//! every call, so an edit shows without a restart.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use comrak::Options;
use mailgate_core::kernel::{Result, async_trait};
use mailgate_core::pages::{Page, Source, is_slug, no_page};

/// The most that is read of one file.
const MAX_FILE: u64 = 256 << 10;

pub struct Folder(PathBuf);

impl Folder {
    pub fn new(dir: impl Into<PathBuf>) -> Folder {
        Folder(dir.into())
    }
}

struct Entry {
    order: u16,
    slug: String,
    path: PathBuf,
}

/// The order and the slug in the name of a file, if it is a page.
fn parts(name: &str) -> Option<(u16, &str)> {
    let stem = name.strip_suffix(".md")?;
    let numbered = stem.split_once('-').filter(|(order, slug)| {
        order.len() <= 3 && order.bytes().all(|b| b.is_ascii_digit()) && is_slug(slug)
    });
    match numbered {
        Some((order, slug)) => Some((order.parse().ok()?, slug)),
        None => is_slug(stem).then_some((0, stem)),
    }
}

/// The pages in the operator's order.
fn entries(dir: &Path) -> Result<Vec<Entry>> {
    let mut list = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some((order, slug)) = name.to_str().and_then(parts)
            && !entry.file_type()?.is_dir()
        {
            list.push(Entry {
                order,
                slug: slug.into(),
                path: entry.path(),
            });
        }
    }
    list.sort_by(|a, b| (a.order, &a.slug).cmp(&(b.order, &b.slug)));
    Ok(list)
}

/// The page with its text still in Markdown.
fn read(e: Entry) -> Result<(Page, String)> {
    let mut text = Vec::new();
    File::open(e.path)?.take(MAX_FILE).read_to_end(&mut text)?;
    let text = String::from_utf8_lossy(&text).into_owned();
    let title = text.lines().find_map(|l| l.trim().strip_prefix("# "));
    let page = Page {
        title: title.map_or(e.slug.as_str(), str::trim).into(),
        slug: e.slug,
        html: String::new(),
    };
    Ok((page, text))
}

/// Renders GitHub's Markdown. Raw HTML and dangerous links are left out, as is
/// the way of comrak unless it is told otherwise.
fn render(text: &str) -> String {
    let mut options = Options::default();
    options.extension.autolink = true;
    options.extension.strikethrough = true;
    options.extension.table = true;
    options.extension.tasklist = true;
    comrak::markdown_to_html(text, &options)
}

/// Files are read on a thread of their own, for reading one blocks.
async fn aside<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await?
}

#[async_trait]
impl Source for Folder {
    async fn list(&self) -> Result<Vec<Page>> {
        let dir = self.0.clone();
        aside(move || {
            let pages = entries(&dir)?.into_iter().map(read);
            pages.map(|read| Ok(read?.0)).collect()
        })
        .await
    }

    async fn get(&self, slug: &str) -> Result<Page> {
        let (dir, slug) = (self.0.clone(), slug.to_owned());
        aside(move || {
            let found = entries(&dir)?.into_iter().find(|e| e.slug == slug);
            let (page, text) = read(found.ok_or_else(|| no_page(&slug))?)?;
            let html = render(&text);
            Ok(Page { html, ..page })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use mailgate_core::kernel::Kind;

    use super::*;

    #[test]
    fn names() {
        for (name, want) in [
            ("imprint.md", Some((0, "imprint"))),
            ("10-imprint.md", Some((10, "imprint"))),
            ("007-a-b.md", Some((7, "a-b"))),
            ("2026-terms.md", Some((0, "2026-terms"))),
            ("10-.md", Some((0, "10-"))),
            ("-a.md", None),
            ("Bad Name.md", None),
            ("imprint.MD", None),
            ("notes.txt", None),
            (".md", None),
        ] {
            assert_eq!(parts(name), want, "{name}");
        }
    }

    #[tokio::test]
    async fn folder() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
        write(
            "20-privacy.md",
            "Since 2026.\n\n # Privacy \n\nWe keep *little*.\n",
        );
        write(
            "10-imprint.md",
            "# Imprint\n\nAda<script>alert(1)</script>\n",
        );
        write("5-plain.md", "No title.");
        write("Bad Name.md", "# ignored");
        fs::create_dir(dir.path().join("folder.md")).unwrap();
        let f = Folder::new(dir.path());

        let list = f.list().await.unwrap();
        let list: Vec<_> = list.iter().map(|p| (&*p.slug, &*p.title)).collect();
        let want = [
            ("plain", "plain"),
            ("imprint", "Imprint"),
            ("privacy", "Privacy"),
        ];
        assert_eq!(list, want);
        let p = f.get("imprint").await.unwrap();
        assert_eq!(p.title, "Imprint");
        assert!(p.html.contains("<h1>Imprint</h1>"), "{}", p.html);
        assert!(!p.html.contains("<script>"), "{}", p.html);
        let e = f.get("nope").await.unwrap_err();
        assert!(e.is(Kind::NotFound), "{e}");

        // It is read again on every call, and only its beginning.
        write("5-plain.md", &"ä".repeat(MAX_FILE as usize));
        let p = f.get("plain").await.unwrap();
        assert_eq!(p.html.matches('ä').count() as u64, MAX_FILE / 2);
        drop(dir);
        assert!(f.list().await.unwrap_err().kind().is_none());
    }

    #[test]
    fn markdown() {
        for (text, want) in [
            (
                "Write to ada@example.org",
                "<a href=\"mailto:ada@example.org\">ada@example.org</a>",
            ),
            (
                "See https://example.org/a",
                "<a href=\"https://example.org/a\">",
            ),
            ("[x](javascript:alert(1))", "<a href=\"\">x</a>"),
            ("~~old~~", "<del>old</del>"),
            ("|a|\n|-|\n|b|", "<td>b</td>"),
            ("- [x] done", "type=\"checkbox\""),
            ("<b>bold</b>", "<!-- raw HTML omitted -->bold"),
        ] {
            let html = render(text);
            assert!(html.contains(want), "{text}: {html}");
        }
    }
}
