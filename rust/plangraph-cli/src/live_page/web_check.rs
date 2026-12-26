//! Whether a build output is a complete page made of the kinds of files a release may hold.

use super::web_release::Files;
use regex::Regex;
use std::sync::LazyLock;

const KINDS: [&str; 5] = [".js", ".css", ".woff2", ".svg", ".png"];

/// What a page and its assets name by relative address: start page, worker, chunks and styles.
static IN_PAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\b(?:src|href)=(?:"([^"]*)"|'([^']*)')"#).unwrap());
/// What a script writes is no address of the page: the old page builds links in its own.
static SCRIPT_BODY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?s)(<script\b[^>]*>).*?</script>"#).unwrap());
static IN_SCRIPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?:new URL\(\s*["'`]([^"'`$]+)["'`]\s*,\s*import\.meta\.url|(?:\bfrom|\bimport\s*\(?)\s*["'`](\.\.?/[^"'`$\s]+\.(?:js|css))["'`])"#,
    )
    .unwrap()
});
static IN_STYLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"url\(\s*["']?([^"')]+)["']?\s*\)"#).unwrap());
static SCRIPT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<script\b[^>]*\bsrc=["'][^"']"#).unwrap());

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
    let root = page.contains(r#"id="root""#) || page.contains("id='root'");
    if !root || !SCRIPT.is_match(&page) {
        return Some("the built index.html has no root element or no script".into());
    }
    files.keys().find_map(|name| {
        let lacking = missing(files, name)?;
        Some(format!("the build lacks {lacking}, which {name} names"))
    })
}

/// The first file that `name` names by address and that is not among `files`.
pub(super) fn missing(files: &Files, name: &str) -> Option<String> {
    references(files, name)
        .into_iter()
        .find(|target| !files.contains_key(target))
}

/// Local dependencies of an HTML, JS or CSS file in the build.
pub(super) fn references(files: &Files, name: &str) -> Vec<String> {
    let Some((bytes, (_, extension))) = files.get(name).zip(name.rsplit_once('.')) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(bytes);
    let (pattern, text) = match extension {
        "html" => (&IN_PAGE, SCRIPT_BODY.replace_all(&text, "$1</script>")),
        "js" => (&IN_SCRIPT, text),
        "css" => (&IN_STYLE, text),
        _ => return Vec::new(),
    };
    pattern
        .captures_iter(&text)
        .filter_map(|found| target(name, found.iter().skip(1).flatten().next()?.as_str()))
        .collect()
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

#[cfg(test)]
#[path = "web_check_tests.rs"]
mod tests;
