//! Whether a build output is a complete page made of the kinds of files a release may hold.

use super::web_release::Files;
use regex::Regex;
use std::sync::LazyLock;

const KINDS: [&str; 5] = [".js", ".css", ".woff2", ".svg", ".png"];

/// What a page and its assets name by relative address: start page, worker, chunks and styles.
static IN_PAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\b(?:src|href)="([^"]*)""#).unwrap());
static IN_SCRIPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?:new URL\(\s*["'`]([^"'`$]+)["'`]\s*,\s*import\.meta\.url|(?:\bfrom|\bimport\s*\()\s*["'`](\.\.?/[^"'`$\s]+\.(?:js|css))["'`])"#,
    )
    .unwrap()
});
static IN_STYLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"url\(\s*["']?([^"')]+)["']?\s*\)"#).unwrap());
static SCRIPT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<script\b[^>]*\bsrc="[^"]"#).unwrap());

/// The first reason to refuse the build.
pub(super) fn refusal(files: &Files) -> Option<String> {
    let allowed = |name: &str| {
        name == "index.html"
            || name.starts_with("assets/") && KINDS.iter().any(|kind| name.ends_with(kind))
    };
    if let Some(name) = files.keys().find(|name| !allowed(name)) {
        return Some(format!("unexpected file in the build output: {name}"));
    }
    let Some(page) = files.get("index.html") else {
        return Some("npm run build wrote no dist/index.html".into());
    };
    let page = String::from_utf8_lossy(page);
    if !page.contains(r#"id="root""#) || !SCRIPT.is_match(&page) {
        return Some("the built index.html has no root element or no script".into());
    }
    for (name, bytes) in files {
        let pattern = match name.rsplit_once('.').map(|(_, kind)| kind) {
            Some("html") => &IN_PAGE,
            Some("js") => &IN_SCRIPT,
            Some("css") => &IN_STYLE,
            _ => continue,
        };
        let text = String::from_utf8_lossy(bytes);
        for found in pattern.captures_iter(&text) {
            let address = found.iter().skip(1).flatten().next();
            if let Some(target) = address.and_then(|found| target(name, found.as_str())) {
                if !files.contains_key(&target) {
                    return Some(format!("the build lacks {target}, which {name} names"));
                }
            }
        }
    }
    None
}

/// The build file an address in `from` leads to; `None` for what is no file of the build.
fn target(from: &str, address: &str) -> Option<String> {
    let path = address.split(['?', '#']).next().unwrap_or_default();
    if path.is_empty() || path.starts_with("data:") || path.contains("//") {
        return None;
    }
    // An address from the root of the server would break under any other path: keep its slash.
    if path.starts_with('/') {
        return Some(path.to_owned());
    }
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for part in path.split('/') {
        match part {
            "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}
