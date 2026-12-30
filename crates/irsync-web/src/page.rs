//! The page: the built app in app/, compiled in (see build.rs).

use axum::extract::Path;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};

include!(concat!(env!("OUT_DIR"), "/app_files.rs"));

/// The file at `path` (`/index.html`, `/assets/NAME`), if the page has it.
fn file(path: &str) -> Option<&'static [u8]> {
    FILES.iter().find(|(p, _)| *p == path).map(|(_, b)| *b)
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// `GET /`: the page.
pub async fn index() -> Response {
    match file("/index.html") {
        Some(b) => ([(header::CONTENT_TYPE, content_type("/index.html"))], b).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            "this irsync was built without its web admin panel",
        )
            .into_response(),
    }
}

/// `GET /assets/NAME`: the page's script, WebAssembly and stylesheet.
/// Their names hold a hash of their content, so a browser may keep them.
pub async fn asset(Path(name): Path<String>) -> Response {
    let path = format!("/assets/{name}");
    match file(&path) {
        Some(b) => (
            [
                (header::CONTENT_TYPE, content_type(&path)),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            ],
            b,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_and_what_it_loads_are_built_in() {
        let index = std::str::from_utf8(file("/index.html").expect("index.html")).unwrap();
        // Every asset the page names is there.
        for part in index.split("/./assets/").skip(1) {
            let name = part.split('"').next().unwrap();
            assert!(
                file(&format!("/assets/{name}")).is_some(),
                "{name} is missing"
            );
        }
        let kinds: Vec<&str> = FILES.iter().map(|(p, _)| content_type(p)).collect();
        assert!(kinds.contains(&"application/wasm"), "{kinds:?}");
        assert!(kinds.contains(&"text/css; charset=utf-8"), "{kinds:?}");
    }
}
