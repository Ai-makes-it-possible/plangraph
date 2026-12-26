//! HTTP and release-file checks for the anonymous connection audit.

use super::{DAY, FLEET_AGE};
use crate::live_page::{web_check, web_release::Files};
use serde_json::Value;
use std::{io::Read, sync::LazyLock};
use url::Url;

pub(super) struct Reply {
    pub(super) status: u16,
    pub(super) mime: String,
    pub(super) location: Option<String>,
    pub(super) modified: Option<i64>,
    pub(super) bytes: Vec<u8>,
}

pub(super) struct Site {
    pub(super) base: Url,
    pub(super) agent: ureq::Agent,
}

impl Site {
    /// Read the first response only. No ambient proxy, credentials, redirects or cookies.
    pub(super) fn read(&self, url: &Url, method: &str, body: bool) -> Result<Reply, String> {
        let request = url.as_str();
        let mut response = if method == "POST" {
            // The empty, untyped body cannot be an owner write request.
            self.agent.post(request).send(&[] as &[u8])
        } else {
            self.agent.get(request).call()
        }
        .map_err(|e| format!("HTTP request failed: {e}"))?;
        let header = |name| response.headers().get(name).and_then(|h| h.to_str().ok());
        let mut reply = Reply {
            status: response.status().as_u16(),
            mime: header("content-type").unwrap_or_default().to_owned(),
            location: header("location").map(str::to_owned),
            modified: header("last-modified").and_then(timestamp),
            bytes: Vec::new(),
        };
        if body && reply.status == 200 {
            const LIMIT: u64 = 32 << 20;
            response
                .body_mut()
                .as_reader()
                .take(LIMIT + 1)
                .read_to_end(&mut reply.bytes)
                .map_err(|error| format!("unreadable body: {error}"))?;
            if reply.bytes.len() as u64 > LIMIT {
                return Err("response is larger than 32 MiB".into());
            }
        }
        Ok(reply)
    }

    /// Resolve a site-relative address without following redirects.
    pub(super) fn get(&self, path: &str, body: bool) -> Result<Reply, String> {
        self.read(
            &self.base.join(path).map_err(|e| e.to_string())?,
            "GET",
            body,
        )
    }

    /// Read a JSON object and verify the publication age.
    pub(super) fn data(&self, path: &str) -> Result<(Value, String), String> {
        let reply = self.get(path, true)?;
        data_reply(&reply, path, chrono::Utc::now().timestamp())
    }

    /// Check an old address delivers HTML or leads directly to the replacement.
    pub(super) fn old(&self, path: &str) -> Result<String, String> {
        let reply = self.get(path, true)?;
        legacy(&self.base, path, &reply)
    }

    /// Visit the supplied referring pages and verify a link to this deployment.
    pub(super) fn links(&self, pages: &[Url]) -> Result<String, String> {
        for (index, page) in pages.iter().enumerate() {
            let reply = self.read(page, "GET", true)?;
            require(&reply, "text/html")
                .map_err(|why| format!("referring page {}: {why}", index + 1))?;
            if !links_to(&self.base, page, &String::from_utf8_lossy(&reply.bytes)) {
                return Err(format!(
                    "referring page {} has no link to this /next/",
                    index + 1
                ));
            }
        }
        Ok(format!("{} referring pages linked", pages.len()))
    }
}

/// Read the timestamp from the source where the API carries one.
pub(super) fn data_reply(reply: &Reply, path: &str, now: i64) -> Result<(Value, String), String> {
    require(reply, "application/json")?;
    let data: Value = serde_json::from_slice(&reply.bytes).map_err(|_| "invalid JSON")?;
    if !data.is_object() {
        return Err("expected a JSON object".into());
    }
    if path == "plan.json" && !data["items"].is_array() {
        return Err("plan items unreadable".into());
    }
    if path == "kg-export.json" && data["enabled"] == false {
        return Err("knowledge export is disabled".into());
    }
    let (stamp, limit) = match path {
        "agents.json" => (data["generated_at"].as_str().and_then(timestamp), FLEET_AGE),
        "plan.json" => (
            data["keeper_read_at"].as_str().and_then(timestamp),
            FLEET_AGE,
        ),
        _ => (reply.modified, DAY),
    };
    let elapsed = age(stamp, now, limit)?;
    Ok((data, format!("{path}, {elapsed}s old")))
}

/// A direct legacy page or an exact redirect leaves old bookmarks usable.
pub(super) fn legacy(base: &Url, path: &str, reply: &Reply) -> Result<String, String> {
    if matches!(reply.status, 301 | 302 | 303 | 307 | 308)
        && reply
            .location
            .as_deref()
            .and_then(|location| base.join(location).ok())
            .as_ref()
            == Some(base)
    {
        return Ok(format!("{path} redirects to /next/"));
    }
    require(reply, "text/html")?;
    if !String::from_utf8_lossy(&reply.bytes).contains("PlanUI") {
        return Err("200 HTML without the legacy interface".into());
    }
    Ok(format!("{path} serves the legacy interface"))
}

/// The actual anchor must resolve to this deployment.
pub(super) fn links_to(base: &Url, page: &Url, html: &str) -> bool {
    static HREF: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"(?i)<a\b[^>]*\shref\s*=\s*["']([^"']+)["']"#).unwrap()
    });
    HREF.captures_iter(html).any(|found| {
        page.join(&found[1]).ok().is_some_and(|mut url| {
            url.set_fragment(None);
            &url == base
        })
    })
}

/// Require both the HTTP result and representation, rejecting success-shaped fallback HTML.
pub(super) fn require(reply: &Reply, mime: &str) -> Result<(), String> {
    if reply.status == 200 && reply.mime.split(';').next() == Some(mime) {
        Ok(())
    } else {
        Err(format!(
            "expected HTTP 200 {mime}, got {} {}",
            reply.status, reply.mime
        ))
    }
}

/// Require precisely the anonymous-edge refusal.
pub(super) fn refused(status: u16) -> Result<(), String> {
    (status == 401)
        .then_some(())
        .ok_or_else(|| format!("expected 401, got {status}"))
}

/// Read the publisher's UTC timestamps or HTTP's Last-Modified.
pub(super) fn timestamp(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .or_else(|_| chrono::DateTime::parse_from_rfc2822(text))
        .ok()
        .map(|time| time.timestamp())
}

/// A missing, future or expired time is unknown or stale, never zero.
pub(super) fn age(stamp: Option<i64>, now: i64, limit: i64) -> Result<i64, String> {
    let elapsed = now
        .checked_sub(stamp.ok_or("age unknown: timestamp missing or unreadable")?)
        .filter(|age| *age >= 0)
        .ok_or("age unknown: timestamp lies ahead")?;
    if elapsed > limit {
        Err(format!("{elapsed}s old, limit {limit}s"))
    } else {
        Ok(elapsed)
    }
}

/// Walk the same local build references the publisher validates.
pub(super) fn libraries(site: &Site, start: &[u8]) -> Result<String, String> {
    let mut files = Files::from([("index.html".to_owned(), start.to_vec())]);
    let mut queue = vec!["index.html".to_owned()];
    while let Some(name) = queue.pop() {
        for path in web_check::references(&files, &name) {
            if files.contains_key(&path) {
                continue;
            }
            if !path.starts_with("assets/")
                || path.split('/').any(|part| matches!(part, "." | ".." | ""))
            {
                return Err(format!("unexpected asset path {path}"));
            }
            if files.len() >= 256 {
                return Err("more than 255 build assets".into());
            }
            let mime = match path.rsplit('.').next() {
                Some("js") => "text/javascript",
                Some("css") => "text/css",
                Some("woff2") => "font/woff2",
                Some("svg") => "image/svg+xml",
                Some("png") => "image/png",
                _ => return Err(format!("unsupported asset type {path}")),
            };
            let reply = site.get(&path, true)?;
            if mime != "text/javascript"
                || reply.mime.split(';').next() != Some("application/javascript")
            {
                require(&reply, mime).map_err(|why| format!("{path}: {why}"))?;
            } else if reply.status != 200 {
                return Err(format!("{path}: HTTP {}", reply.status));
            }
            if reply.bytes.is_empty() {
                return Err(format!("{path}: empty asset"));
            }
            queue.push(path.clone());
            files.insert(path, reply.bytes);
        }
    }
    if !files
        .keys()
        .any(|path| path.starts_with("assets/") && path.ends_with(".js"))
    {
        return Err("the start page references no locally served JavaScript asset".into());
    }
    web_check::refusal(&files).map_or_else(|| Ok(format!("{} assets served", files.len() - 1)), Err)
}
