//! Install release-managed user services from the activated checkout.
use super::health_checks::command;
use crate::atomic;
use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

/// Publish tracked definitions and restart their services before checking their health.
pub(super) fn activate(
    repo: &Path,
    home: &Path,
    sha: &str,
    names: &[String],
    drop_ins: &[PathBuf],
) -> Result<(), String> {
    if names.is_empty() {
        return Ok(());
    }
    let target = super::restore::unit_dir(home);
    fs::create_dir_all(&target).map_err(|error| error.to_string())?;
    let render = render_state(home, names);
    if let Some(path) = &render {
        let state = serde_json::json!({"green_sha": sha, "green_since": chrono::Utc::now().timestamp(), "alerted": null});
        atomic::write(path, state.to_string().as_bytes())
            .map_err(|error| format!("plangraph-render.service state: {error}"))?;
    }
    for name in names {
        install(repo, name, &target.join(name), render.as_deref())?;
    }
    for path in drop_ins {
        retire_execution_override(path)?;
    }
    reload(repo)?;
    control(repo, "restart", names.iter().map(String::as_str))
}

/// The pinned green state consumed by the trusted renderer during rollout.
pub(super) fn render_state(home: &Path, names: &[String]) -> Option<PathBuf> {
    names
        .iter()
        .any(|name| name == "plangraph-render.service")
        .then(|| super::state_path(home).join("host-sync-render.json"))
}

/// Collect the user drop-ins whose retired checkout settings need a rollback copy.
pub(super) fn drop_ins(directory: &Path, names: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut paths = std::collections::BTreeSet::new();
    for name in names.iter().filter(|name| managed(name)) {
        let template = name
            .starts_with("liveness-watchdog@")
            .then_some("liveness-watchdog@.service");
        for unit in std::iter::once(name.as_str()).chain(template) {
            let dir = directory.join(format!("{unit}.d"));
            match fs::symlink_metadata(&dir) {
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => {
                    return Err(format!(
                        "{}: unit drop-in directory must be a regular directory",
                        dir.display()
                    ))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("{}: {error}", dir.display())),
            }
            for entry in
                fs::read_dir(&dir).map_err(|error| format!("{}: {error}", dir.display()))?
            {
                let path = entry.map_err(|error| error.to_string())?.path();
                if path.extension() == Some(OsStr::new("conf")) {
                    paths.insert(path);
                }
            }
        }
    }
    Ok(paths.into_iter().collect())
}

/// Remove the stale worktree and command overrides while preserving other site settings.
fn retire_execution_override(path: &Path) -> Result<(), String> {
    let old = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut service = false;
    let mut continuation = false;
    let mut updated = String::new();
    for line in old.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && !continuation {
            service = trimmed == "[Service]";
        }
        let checkout_override = service && trimmed.split_once('=').is_some_and(|(key, value)| {
            matches!(key.trim(), "ExecStart" | "WorkingDirectory")
                || key.trim() == "Environment" && {
                    let words = crate::deploy_manifest::scan::systemd_words(value);
                    matches!(words.as_slice(), [variable] if variable.starts_with("PYTHONPATH="))
                }
        });
        if continuation || checkout_override {
            continuation = trimmed.ends_with('\\');
        } else {
            updated.push_str(line);
        }
    }
    if old != updated {
        atomic::write_keeping_permissions(path, updated.as_bytes())
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(())
}

/// The services whose source paths follow the activated checkout.
fn managed(name: &str) -> bool {
    matches!(
        name,
        "plangraph-keeper.service"
            | "plangraph-stall-watchdog.service"
            | "plangraph-md-sync.service"
            | "plangraph-render.service"
    ) || name.starts_with("liveness-watchdog@") && name.ends_with(".service")
}

/// Accept an installed unit name, including an instance, outside the running rollout timer.
pub(super) fn valid(name: &str) -> bool {
    !name.starts_with(['.', '-'])
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-@".contains(&byte))
        && [".service", ".timer"].iter().any(|suffix| {
            name.strip_suffix(suffix)
                .is_some_and(|stem| !stem.is_empty())
        })
        && !matches!(
            name,
            "plangraph-host-sync.service" | "plangraph-host-sync.timer"
        )
}

/// Find the tracked template for the configured service or timer instance.
fn source(name: &str) -> String {
    match name {
        "plangraph-stall-watchdog.service" => "deploy/watchdog/watchdog.service".into(),
        "plangraph-stall-watchdog.timer" => "deploy/watchdog/watchdog.timer".into(),
        name if name.starts_with("liveness-watchdog@") => {
            let suffix = if name.ends_with(".service") {
                "service"
            } else {
                "timer"
            };
            format!("deploy/liveness/liveness-watchdog@.{suffix}")
        }
        _ => format!("deploy/systemd/{name}"),
    }
}

/// Render the existing release unit paths against the actual checkout and publish the definition.
fn install(
    repo: &Path,
    name: &str,
    destination: &Path,
    render_state: Option<&Path>,
) -> Result<(), String> {
    let from = repo.join(source(name));
    let meta = fs::symlink_metadata(&from).map_err(|error| format!("{name}: {error}"))?;
    if !meta.is_file() {
        return Err(format!("{name}: candidate unit is not a regular file"));
    }
    let content = fs::read_to_string(&from).map_err(|error| format!("{name}: {error}"))?;
    if !managed(name) {
        return atomic::copy(&from, destination).map_err(|error| format!("{name}: {error}"));
    }
    let unit_path = |path: &Path| {
        path.to_str()
            .filter(|root| !root.contains(['\n', '\r', '\0', '"', '\\', '$']))
            .map(|path| path.replace('%', "%%"))
            .ok_or_else(|| format!("{name}: path cannot be represented in a systemd unit"))
    };
    let root = unit_path(repo)?;
    let mut content = content
        .replace("%h/code/plangraph", &root)
        .replace("@ROOT@", &root)
        .replace("@PYTHON@", "/usr/bin/python3");
    if name == "plangraph-render.service" {
        let state = unit_path(render_state.ok_or("render activation lacks a pinned state path")?)?;
        let launcher = format!(
            "/usr/bin/env \"PLANGRAPH_LIVE_TREE={root}\" \"PLANGRAPH_STATE={state}\" /bin/bash"
        );
        // The rollout already checked CI for this exact SHA. The trusted export
        // uses that pin without independently fetching or advancing the checkout.
        content = content
            .split_inclusive('\n')
            .filter(|line| {
                !(line.starts_with("ExecStartPre=")
                    && line.contains("plangraph.live_follow follow"))
            })
            .collect::<String>()
            .replace("ExecStart=/bin/bash ", &format!("ExecStart={launcher} "))
            .replace(
                "ExecStopPost=-/bin/bash ",
                &format!("ExecStopPost=-{launcher} "),
            );
    }
    atomic::write(destination, content.as_bytes()).map_err(|error| format!("{name}: {error}"))
}

/// Refresh systemd's view of installed definitions.
pub(super) fn reload(repo: &Path) -> Result<(), String> {
    command(repo, OsStr::new("systemctl"), &["--user", "daemon-reload"]).map(|_| ())
}

/// Restart or stop each selected service under the user manager. Timers keep their schedule.
pub(super) fn control<'a>(
    repo: &Path,
    action: &'a str,
    names: impl Iterator<Item = &'a str>,
) -> Result<(), String> {
    let mut args = vec!["--user", action, "--"];
    args.extend(names.filter(|name| name.ends_with(".service")));
    if args.len() > 3 {
        command(repo, OsStr::new("systemctl"), &args)?;
    }
    Ok(())
}
