//! Serves the built web app. The build copies webui/build into dist/; only
//! dist/.gitkeep is checked in, so everything compiles without it.

use std::borrow::Cow;

use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rust_embed::{Embed, EmbeddedFile};

#[derive(Embed)]
#[folder = "dist"]
#[exclude = ".gitkeep"]
struct Dist;

/// Finds a file of the app by its path.
pub type Files = fn(&str) -> Option<(Cow<'static, [u8]>, String)>;

/// The built app, or nothing if there is none.
pub fn embedded() -> Option<Files> {
    Dist::get("index.html")?;
    Some(|path| {
        let EmbeddedFile { data, metadata } = Dist::get(path)?;
        let mime = metadata.mimetype();
        let text = mime.starts_with("text/") && !mime.contains("charset");
        let charset = if text { "; charset=utf-8" } else { "" };
        Some((data, format!("{mime}{charset}")))
    })
}

/// Serves files and answers every other path with index.html, where the app's
/// router takes over.
pub fn serve(files: Files, method: &Method, path: &str) -> Response {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return (StatusCode::METHOD_NOT_ALLOWED, "method not allowed\n").into_response();
    }
    let path = path.trim_start_matches('/');
    let answer = |(data, mime): (Cow<'static, [u8]>, String), cache: &'static str| {
        let mut res = ([(header::CONTENT_TYPE, mime)], data).into_response();
        if !cache.is_empty() {
            let cache = header::HeaderValue::from_static(cache);
            res.headers_mut().insert(header::CACHE_CONTROL, cache);
        }
        res
    };
    if path != "index.html"
        && let Some(file) = files(path)
    {
        let immutable = path.starts_with("_app/immutable/");
        let cache = "public, max-age=31536000, immutable";
        return answer(file, if immutable { cache } else { "" });
    }
    // A file of an older build: not the app, or the browser would read HTML
    // as a script.
    if path.starts_with("_app/") {
        return (StatusCode::NOT_FOUND, "404 page not found\n").into_response();
    }
    match files("index.html") {
        Some(file) => answer(file, "no-cache"),
        None => (StatusCode::NOT_FOUND, "404 page not found\n").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_browser_gets() {
        let files: Files = |path| {
            let found = ["index.html", "sw.js", "_app/immutable/a.js"].contains(&path);
            found.then(|| (path.as_bytes().to_vec().into(), "text/plain".to_owned()))
        };
        for (method, path, status, cache) in [
            (Method::GET, "/", 200, "no-cache"),
            (Method::HEAD, "/drafts/1", 200, "no-cache"),
            (Method::GET, "/index.html", 200, "no-cache"),
            (Method::GET, "/sw.js", 200, ""),
            (
                Method::GET,
                "/_app/immutable/a.js",
                200,
                "public, max-age=31536000, immutable",
            ),
            (Method::GET, "/_app/immutable/old.js", 404, ""),
            (Method::POST, "/", 405, ""),
        ] {
            let res = serve(files, &method, path);
            let got = res.headers().get(header::CACHE_CONTROL);
            let got = got.map_or("", |v| v.to_str().unwrap());
            assert_eq!(
                (res.status().as_u16(), got),
                (status, cache),
                "{method} {path}"
            );
        }
    }
}
