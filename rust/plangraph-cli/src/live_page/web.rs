//! Compose the served folder from the rendered page, the built interface and the data files.

use super::{
    publish,
    web_build::{self, Npm},
    web_deployment, web_history, web_readers,
    web_release::{self, Files},
    web_source, web_stamp, web_telemetry, Config,
};
#[path = "web_settings.rs"]
mod web_settings;
use serde::{de::IgnoredAny, Deserialize};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use web_settings::publish_settings;
pub(super) use web_settings::{sync_settings, SettingsPublication};

/// The element of the rendered page that holds the plan it was rendered from.
const SNAPSHOT: &str = r#"<script type="application/json" id="snapshot-data">"#;
/// One build may take five minutes; a second publication waits for it.
const BUILD_LIMIT: Duration = Duration::from_secs(300);
const LOCK_WAIT: Duration = Duration::from_secs(360);
/// The deadline the renderer gives the same publication step.
const PUBLISH_LIMIT: Duration = Duration::from_secs(10);
/// The host permits user namespaces to this path only, so no copy of the program is started.
const BWRAP: &str = "/usr/bin/bwrap";

pub(super) struct Web {
    /// Serve the old page instead of the interface.
    old: bool,
    groups: Option<PathBuf>,
    /// The settings that name the readers, for their data files.
    readers: Option<PathBuf>,
    /// The service environment, for the publication step of the agent list.
    env: BTreeMap<String, String>,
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
            readers: get("PLANGRAPH_WEB_READERS").map(PathBuf::from),
            env: env.clone(),
            npm: Npm {
                path: words("PATH"),
                sha,
                limit: BUILD_LIMIT,
                bwrap: BWRAP.into(),
                home: words("HOME").into(),
                account_home: pg_worker_core::user_database::account_home().ok(),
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

/// Withdraw what a lost word list leaves behind, before any step that can stop a publication.
pub(super) fn withdraw(out: &Path, env: &BTreeMap<String, String>) -> io::Result<()> {
    if crate::settings_page::words(env).is_some() || !out.join("site").exists() {
        return Ok(());
    }
    let _held = crate::atomic::lock_for(&out.join("web-release"), LOCK_WAIT)?;
    crate::settings_page::withdraw_unmasked(out, env)
}

/// Publish `site/` beside `plan-cdn.html`. A fault leaves the old release served.
pub(super) fn publish(cfg: &Config, web: &Web, page: &Path, alert: &dyn Fn(&str) -> bool) -> i32 {
    let path = cfg.state.with_file_name("web-alerts.json");
    // Beside the site, so that two state folders cannot write it at once.
    let lock = crate::atomic::lock_for(&cfg.out.join("web-release"), LOCK_WAIT);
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
    // First: a release that stops below leaves the served one as it is.
    crate::settings_page::withdraw_unmasked(&cfg.out, &web.env)?;
    web_release::sanitize_agents(&cfg.out.join("site"))?;
    let html = fs::read_to_string(page)?;
    let mut files = Files::new();
    if web.old {
        old_page(cfg, &html, &mut files)?;
    } else {
        let cache = cfg.state.with_file_name("web-builds");
        // The export does not change during a run: one unit runs one publication at a time.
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
        if !snapshot(&html).is_some_and(holds_items) {
            return Err(io::Error::other(
                "plan.json: the page holds no readable plan, so the interface is not switched",
            ));
        }
    }
    let mut faults = data(cfg, web, &html, &mut files)?;
    if !web.old {
        publish_settings(cfg, web, &mut files, &mut faults);
    }
    if web
        .env
        .get("PG_TOKEN_FILE")
        .is_some_and(|path| !path.is_empty())
    {
        let progress = cfg.state.with_file_name("project-no-progress.json");
        crate::owner_web::progress::publish(&progress, &web.env, &mut files);
    }
    if let Some(path) = &web.readers {
        faults.extend(web_readers::add(path, &mut files).map(str::to_owned));
    }
    if !web.old {
        web_deployment::add(&mut files);
    }
    let faults = faults.join("; ");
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

/// The interface shows nothing without the items of the plan. An array would also fill `Plan`.
fn holds_items(plan: &str) -> bool {
    #[derive(Deserialize)]
    struct Plan {
        #[serde(rename = "items")]
        _items: Vec<IgnoredAny>,
    }
    plan.trim_start().starts_with('{') && serde_json::from_str::<Plan>(plan).is_ok()
}

/// The stored agent list as it may be published: `pg-spawnd` masks it with the current
/// private-word list and redactor, as for the rendered page.
fn published_agents(web: &Web) -> Option<Vec<u8>> {
    let run = |program: &Path| {
        let mut command = Command::new(program);
        command
            .args(["agents-view", "--publish"])
            .env_clear()
            .envs(&web.env)
            .stdin(Stdio::null());
        pg_worker_core::host_command::capture_task(&mut command, PUBLISH_LIMIT)
    };
    let output = spawner_inventory(web.env.get("HOME").map(Path::new), run).ok()?;
    if !output.status.success() {
        return None;
    }
    let mut view = serde_json::from_slice(&output.stdout).ok()?;
    pg_worker_core::agents_web::retain_public(&mut view)?;
    Some(view.to_string().into_bytes())
}

/// Find the same spawner in an interactive shell and in a service with a reduced PATH.
/// The installed fallback requires a nonempty home directory.
pub(super) fn spawner_inventory(
    home: Option<&Path>,
    mut run: impl FnMut(&Path) -> io::Result<std::process::Output>,
) -> io::Result<std::process::Output> {
    match run(Path::new("pg-spawnd")) {
        // A service unit may lack the folder that host-sync installs into.
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let home = home.filter(|path| !path.as_os_str().is_empty());
            run(&home.ok_or(error)?.join(".local/bin/pg-spawnd"))
        }
        output => output,
    }
}

/// Add the named data files that exist. Returns why one that exists was left out.
fn data(cfg: &Config, web: &Web, html: &str, files: &mut Files) -> io::Result<Vec<String>> {
    let mut faults = Vec::new();
    let mut found = vec![(
        "plan.json",
        snapshot(html).map(|text| {
            web_stamp::plan_bytes(
                text,
                &cfg.state.with_file_name("keeper-read.json"),
                &web.env,
                |line| eprintln!("{line}"),
            )
        }),
    )];
    let agents = web
        .env
        .get("HOME")
        .filter(|home| !home.is_empty())
        .map(|home| Path::new(home).join(".local/state/plangraph/agents-view.json"));
    if let Some(path) = agents {
        // Read here only to refuse a link and to skip a host without a list.
        if web_source::file(&path, "agents.json")?.is_some() {
            match published_agents(web) {
                Some(view) => found.push(("agents.json", Some(view))),
                None => faults.push(
                    "agents.json: left out, pg-spawnd agents-view --publish failed".to_owned(),
                ),
            }
        }
    }
    match crate::settings_page::published(&cfg.export(), &cfg.out, &web.env, &found) {
        Ok(settings) => found.push(("settings.json", settings)),
        Err(reason) => faults.push(format!("settings.json: left out, {reason}")),
    }
    if let Some(path) = &web.groups {
        found.push(("groups.json", groups_source(path)?));
    }
    for (name, path) in [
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
    if !web.old {
        let now = chrono::Utc::now().timestamp();
        let json_file = |name: &str| {
            files
                .get(name)
                .and_then(|bytes| serde_json::from_slice(bytes).ok())
                .unwrap_or_default()
        };
        let inventory = json_file("agents.json");
        let plan = json_file("plan.json");
        let groups = json_file("groups.json");
        let history = web_history::read(web.env.get("HOME").map(String::as_str));
        if let Ok(frames) = &history {
            let value = web_history::project(frames, &inventory, now);
            let bytes = web_history::bounded(
                &value,
                || serde_json::json!({"reason":"Resource history exceeds the publication limit."}),
            );
            files.insert("resource-history.json".into(), bytes);
        }
        let telemetry = web_telemetry::publish(
            cfg,
            &web.env,
            &plan,
            &groups,
            &inventory,
            history.as_deref().map_err(|error| *error),
            now,
        );
        files.insert("telemetry.json".into(), telemetry);
    }
    Ok(faults)
}

/// Keep the groups source clock when a new release rewrites the copied bytes.
fn groups_source(path: &Path) -> io::Result<Option<Vec<u8>>> {
    Ok(
        web_source::file_with_metadata(path, "groups.json")?.map(|(bytes, metadata)| {
            let Ok(mut groups) =
                serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&bytes)
            else {
                return bytes;
            };
            let stamp = metadata
                .modified()
                .ok()
                .map(|time| chrono::DateTime::<chrono::Utc>::from(time).timestamp());
            groups.insert("source_modified_at".into(), serde_json::json!(stamp));
            serde_json::Value::Object(groups).to_string().into_bytes()
        }),
    )
}

#[cfg(test)]
#[path = "web_tests.rs"]
pub(super) mod tests;
