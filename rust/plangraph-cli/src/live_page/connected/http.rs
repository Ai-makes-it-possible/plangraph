//! HTTP and release-file checks for the anonymous connection audit.

use super::{DAY, FLEET_AGE};
use crate::live_page::web_batches::{self, FILE as BATCHES};
use crate::live_page::{web_check, web_release::Files};
use serde_json::Value;
use std::{
    fs::{self, OpenOptions},
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::LazyLock,
    time::Duration,
};
use url::Url;

const LIMIT: u64 = 32 << 20;

pub(super) struct Reply {
    pub(super) status: u16,
    pub(super) mime: String,
    pub(super) location: Option<String>,
    pub(super) bytes: Vec<u8>,
}

impl Reply {
    /// The edge refused an anonymous read before exposing the representation.
    pub(super) fn protected(&self) -> bool {
        matches!(self.status, 401 | 403)
    }
}

pub(super) struct Site {
    pub(super) base: Url,
    agent: ureq::Agent,
}

impl Site {
    /// Create a client that reads a single anonymous response per request.
    pub(super) fn new(base: Url) -> Self {
        Self {
            base,
            agent: ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(10)))
                .build()
                .into(),
        }
    }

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
            bytes: Vec::new(),
        };
        if body && reply.status == 200 {
            reply.bytes = bounded_body(response.body_mut().as_reader())?;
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

    /// Check anonymous access, then validate an owner-supplied copy of the protected JSON.
    pub(super) fn data(
        &self,
        path: &str,
        directory: Option<&Path>,
    ) -> Result<Option<(Value, String)>, String> {
        let mut reply = self.get(path, false)?;
        if !reply.protected() {
            return Err(format!(
                "{path}: expected anonymous access refusal, got HTTP {}",
                reply.status
            ));
        }
        let Some(directory) = directory else {
            return Ok(None);
        };
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(directory.join(path))
            .map_err(|error| format!("{path}: {}", error.kind()))?;
        if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return Err(format!("{path}: expected regular file"));
        }
        reply.bytes = bounded_body(&mut file)?;
        reply.status = 200;
        reply.mime = "application/json".into();
        let (data, reason) = data_reply(&reply, path, chrono::Utc::now().timestamp())?;
        Ok(Some((
            data,
            format!("anonymous access refused, owner copy {reason}"),
        )))
    }

    /// Keep anonymous refusal mandatory when the owner expects batch publication to be off.
    pub(super) fn batches_absent(
        &self,
        directory: Option<&Path>,
    ) -> Result<Option<String>, String> {
        self.data(BATCHES, None)?;
        let Some(directory) = directory else {
            return Ok(None);
        };
        if !directory.is_dir() {
            return Err("the owner data directory is unavailable".into());
        }
        match fs::symlink_metadata(directory.join(BATCHES)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Ok(Some("anonymous access refused, owner file absent".into()))
            }
            Err(error) => Err(format!("{BATCHES}: {}", error.kind())),
            Ok(_) => Err(format!(
                "{BATCHES}: present with batch publication disabled"
            )),
        }
    }

    /// Check an old address delivers HTML or leads directly to the replacement.
    pub(super) fn old(&self, path: &str) -> Result<Option<String>, String> {
        let reply = self.get(path, true)?;
        if reply.protected() {
            return Ok(None);
        }
        let result = legacy(&self.base, path, &reply)?;
        if reply.status == 200 {
            return Err(format!(
                "legacy address is accessible without a login ({result})"
            ));
        }
        Ok(Some(result))
    }

    /// Visit the supplied referring pages and verify a link to this deployment.
    pub(super) fn links(&self, pages: &[Url]) -> Result<Option<String>, String> {
        let mut protected = false;
        for (index, page) in pages.iter().enumerate() {
            let reply = self.read(page, "GET", true)?;
            if reply.protected() {
                protected = true;
                continue;
            }
            require(&reply, "text/html")
                .map_err(|why| format!("referring page {}: {why}", index + 1))?;
            if !links_to(&self.base, page, &String::from_utf8_lossy(&reply.bytes)) {
                return Err(format!(
                    "referring page {} has no link to this /next/",
                    index + 1
                ));
            }
        }
        Ok((!protected).then(|| format!("{} referring pages linked", pages.len())))
    }
}

/// Read at most the representation limit plus one byte to detect overflow.
fn bounded_body(reader: impl Read) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("unreadable body: {error}"))?;
    if bytes.len() as u64 > LIMIT {
        return Err("response is larger than 32 MiB".into());
    }
    Ok(bytes)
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
    if path == "pull-requests.json" && data.get("error") != Some(&Value::Null) {
        return Err("pull-request collector has an error or an unreadable status".into());
    }
    if path == BATCHES && !web_batches::valid(&data) {
        return Err("batch records unreadable".into());
    }
    let (stamp, limit) = match path {
        "agents.json" => (data["generated_at"].as_str().and_then(timestamp), FLEET_AGE),
        "plan.json" => (
            data["keeper_read_at"].as_str().and_then(timestamp),
            FLEET_AGE,
        ),
        "groups.json" => (data["source_modified_at"].as_i64(), DAY),
        "pull-requests.json" => (data["last_good_at"].as_str().and_then(timestamp), DAY),
        "kg-export.json" => (data["generated"].as_str().and_then(timestamp), DAY),
        "resource-history.json" => (data["last_observed_at"].as_i64(), DAY),
        "telemetry.json" | BATCHES => (data["generated_at"].as_i64(), DAY),
        _ => (data["generated_at"].as_str().and_then(timestamp), DAY),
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
            .and_then(|location| base.join(path).ok()?.join(location).ok())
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
    static TAG: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r#"(?is)<!--.*?(?:-->|$)"#,
            r#"|<script(?:\s(?:"[^"]*"|'[^']*'|[^'">])*)?>.*?(?:</script\s*>|$)"#,
            r#"|<style(?:\s(?:"[^"]*"|'[^']*'|[^'">])*)?>.*?(?:</style\s*>|$)"#,
            r#"|<([a-z][a-z0-9:-]*)([\s/](?:"[^"]*"|'[^']*'|[^'">])*)?>"#,
        ))
        .unwrap()
    });
    static ATTR: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"(?i)([^\s/=<>]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?"#)
            .unwrap()
    });
    TAG.captures_iter(html).any(|tag| {
        if !tag
            .get(1)
            .is_some_and(|name| name.as_str().eq_ignore_ascii_case("a"))
        {
            return false;
        }
        let href = ATTR
            .captures_iter(tag.get(2).map_or("", |attrs| attrs.as_str()))
            .find(|attr| attr[1].eq_ignore_ascii_case("href"))
            .and_then(|attr| attr.iter().skip(2).flatten().next());
        href.and_then(|href| page.join(href.as_str()).ok())
            .is_some_and(|mut url| {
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

/// Read the UTC timestamps supplied by publishers and collectors.
pub(super) fn timestamp(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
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

#[cfg(test)]
mod tests {
    /// The HTTP reader never accepts a body over its configured limit.
    #[test]
    fn response_body_has_a_hard_limit() {
        use std::io::Read;
        let body = std::io::repeat(0).take(super::LIMIT + 1);
        assert_eq!(
            super::bounded_body(body).unwrap_err(),
            "response is larger than 32 MiB"
        );
    }
}
