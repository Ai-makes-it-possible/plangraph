//! Compose the served folder from the rendered page, the built interface and the data files.

use super::{
    publish,
    web_build::{self, Npm},
    web_release::{self, Files},
    web_source, Config,
};
use serde::de::IgnoredAny;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

/// The element of the rendered page that holds the plan it was rendered from.
const SNAPSHOT: &str = r#"<script type="application/json" id="snapshot-data">"#;
/// One build may take five minutes; a second publication waits for it.
const BUILD_LIMIT: Duration = Duration::from_secs(300);
const LOCK_WAIT: Duration = Duration::from_secs(360);

pub(super) struct Web {
    /// Serve the old page instead of the interface.
    old: bool,
    groups: Option<PathBuf>,
    npm: Npm,
}

impl Web {
    /// Read the release settings; a bad one is refused before publication writes anything.
    pub(super) fn read(env: &BTreeMap<String, String>) -> Result<Self, String> {
        let get = |name: &str| env.get(name).filter(|value| !value.is_empty());
        let old = match get("PLANGRAPH_WEB_MAIN").map(String::as_str) {
            None | Some("new") => false,
            Some("old") => true,
            Some(_) => return Err("PLANGRAPH_WEB_MAIN must be new or old".into()),
        };
        let sha = get("PLANGRAPH_BUILD_SHA")
            .filter(|sha| sha.bytes().all(|byte| byte.is_ascii_alphanumeric()))
            .map_or_else(|| "unknown".into(), |sha| sha.chars().take(10).collect());
        let words = |name: &str| OsString::from(get(name).map_or("", String::as_str));
        Ok(Self {
            old,
            groups: get("PLANGRAPH_WEB_GROUPS").map(PathBuf::from),
            npm: Npm {
                path: words("PATH"),
                home: words("HOME"),
                sha,
                limit: BUILD_LIMIT,
            },
        })
    }
}

/// Alerts already delivered, so that each fault is reported once and again after it ends.
struct Alerts<'a> {
    path: PathBuf,
    sent: BTreeMap<String, String>,
    send: &'a dyn Fn(&str) -> bool,
}

impl Alerts<'_> {
    /// Log every time; deliver when `key` is new for this kind, and retry until delivered.
    fn raise(&mut self, kind: &str, key: &str, message: &str) {
        eprintln!("live-page: warning: {message}");
        if self.sent.get(kind).is_none_or(|sent| sent != key) && (self.send)(message) {
            self.sent.insert(kind.into(), key.into());
            self.save();
        }
    }

    fn clear(&mut self, kind: &str) {
        if self.sent.remove(kind).is_some() {
            self.save();
        }
    }

    fn save(&self) {
        let saved = serde_json::to_vec(&self.sent)
            .map_err(io::Error::other)
            .and_then(|bytes| crate::atomic::write(&self.path, &bytes));
        if let Err(error) = saved {
            eprintln!("live-page: cannot record the alert ({})", error.kind());
        }
    }
}

/// Publish `site/` beside `plan-cdn.html`. A fault leaves the old release served.
pub(super) fn publish(cfg: &Config, web: &Web, page: &Path, alert: &dyn Fn(&str) -> bool) -> i32 {
    let path = cfg.state.with_file_name("web-alerts.json");
    let lock = crate::atomic::lock_for(&cfg.state.with_file_name("web-release"), LOCK_WAIT);
    let sent = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut alerts = Alerts {
        path,
        sent,
        send: alert,
    };
    match lock.and_then(|_held| release(cfg, web, page, &mut alerts)) {
        Ok(code) => code,
        Err(error) => {
            let reason = error.to_string();
            let message = format!("plangraph web release failed: {reason}");
            alerts.raise("release", &reason, &message);
            1
        }
    }
}

/// Compose and switch one release, under the publication lock.
fn release(cfg: &Config, web: &Web, page: &Path, alerts: &mut Alerts) -> io::Result<i32> {
    let html = fs::read_to_string(page)?;
    let mut files = Files::new();
    if web.old {
        old_page(cfg, &html, &mut files)?;
    } else {
        let cache = cfg.state.with_file_name("web-builds");
        let (built, fault) = web_build::interface(&cache, &cfg.export().join("ui"), &web.npm)?;
        let failed = fault.as_ref().is_some_and(|fault| fault.failed);
        match fault {
            Some(fault) => {
                let effect = if built.is_some() {
                    "the last good build is served"
                } else {
                    "there is no earlier build, so the release is not switched"
                };
                let message = format!("plangraph web interface: {}; {effect}", fault.reason);
                alerts.raise("build", &fault.key, &message);
            }
            None => alerts.clear("build"),
        }
        let Some(built) = built else {
            return Ok(i32::from(failed));
        };
        files.extend(built);
    }
    let faults = data(cfg, web, &html, &mut files)?.join("; ");
    if faults.is_empty() {
        alerts.clear("data");
    } else {
        let message = format!("plangraph web release: {faults}");
        alerts.raise("data", &faults, &message);
    }
    let site = cfg.out.join("site");
    if let Some(warning) = web_release::publish(&site, &web.npm.sha, &files, &|_| Ok(()))? {
        eprintln!("live-page: warning: {warning}");
    }
    alerts.clear("release");
    Ok(0)
}

/// The way back: the old page as the start page, with the graph libraries beside it.
fn old_page(cfg: &Config, html: &str, files: &mut Files) -> io::Result<()> {
    let mut page = html.to_owned();
    let mut unused = String::new();
    let rewrite = publish::rewritable(html);
    let target = if rewrite { &mut page } else { &mut unused };
    for (name, bytes, _) in publish::libraries(cfg, target)? {
        files.insert(format!("lib/{name}"), bytes);
    }
    if !rewrite {
        eprintln!("live-page: warning: {}", publish::UNCHANGED);
    }
    files.insert("index.html".into(), page.into_bytes());
    Ok(())
}

/// The plan the page was rendered from, as the same bytes. Rendering escapes every `<` in it.
fn snapshot(html: &str) -> Option<&str> {
    let start = html.find(SNAPSHOT)? + SNAPSHOT.len();
    let length = html[start..].find("</script>")?;
    Some(&html[start..start + length])
}

/// Add the named data files that exist. Returns those left out for not being a JSON object.
fn data(cfg: &Config, web: &Web, html: &str, files: &mut Files) -> io::Result<Vec<String>> {
    let agents = (!web.npm.home.is_empty())
        .then(|| Path::new(&web.npm.home).join(".local/state/plangraph/agents-view.json"));
    let mut found = vec![(
        "plan.json",
        snapshot(html).map(|text| text.as_bytes().to_vec()),
    )];
    for (name, path) in [
        ("groups.json", web.groups.clone()),
        ("agents.json", agents),
        (
            "pull-requests.json",
            Some(cfg.out.join("pull-requests.json")),
        ),
        ("kg-export.json", Some(cfg.out.join("kg-export.json"))),
    ] {
        if let Some(path) = path {
            found.push((name, web_source::file(&path, name)?));
        }
    }
    let mut faults = Vec::new();
    if found[0].1.is_none() {
        faults.push("plan.json: the page holds no snapshot".to_owned());
    }
    for (name, bytes) in found {
        let Some(bytes) = bytes else { continue };
        if serde_json::from_slice::<BTreeMap<String, IgnoredAny>>(&bytes).is_ok() {
            files.insert(name.into(), bytes);
        } else {
            faults.push(format!("{name}: left out, it is no JSON object"));
        }
    }
    Ok(faults)
}

#[cfg(test)]
#[path = "web_tests.rs"]
mod tests;
