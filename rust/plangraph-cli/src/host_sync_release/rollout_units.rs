//! Install release-managed user services from the activated checkout.
use super::{drop_ins, health_checks::command, restore::Snapshot};
use crate::atomic;
use crate::deploy_manifest::{
    stamp::ReleaseStamp,
    unit_templates::{self, InstallUnits},
};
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
    snapshot: &mut Snapshot,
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
    let plan = plan(repo, sha, names)?;
    let python = crate::site::config::SiteConfig::load(home)?.keeper.python;
    let python = crate::site::host_profile::expand_home(home, &python);
    for (name, source) in &plan.files {
        if snapshot.legacy() && !names.contains(name) {
            continue;
        }
        install(
            repo,
            sha,
            source,
            name,
            &target.join(name),
            render.as_deref(),
            &python,
        )?;
    }
    for path in &snapshot.drop_ins {
        drop_ins::retire(path)?;
    }
    reload(repo)?;
    for name in names.iter().filter(|name| name.ends_with(".service")) {
        snapshot.record_restart(name)?;
        control(repo, "restart", std::iter::once(name.as_str()))?;
    }
    Ok(())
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
    for name in names.iter().filter(|name| name.ends_with(".service")) {
        let template = name
            .split_once('@')
            .map(|(stem, _)| format!("{stem}@.service"));
        for unit in std::iter::once(name.as_str()).chain(template.as_deref()) {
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

/// Resolve unit definitions against the same committed manifest as the binary receipt.
pub(super) fn plan(repo: &Path, sha: &str, names: &[String]) -> Result<InstallUnits, String> {
    let release = ReleaseStamp::from_revision(repo, sha).map_err(|error| error.to_string())?;
    let manifest = release.manifest(repo).map_err(|error| error.to_string())?;
    unit_templates::select(&manifest, names)
}

/// Render the existing release unit paths against the actual checkout and publish the definition.
fn install(
    repo: &Path,
    sha: &str,
    source: &Path,
    name: &str,
    destination: &Path,
    render_state: Option<&Path>,
    python: &Path,
) -> Result<(), String> {
    let path = source
        .to_str()
        .ok_or_else(|| format!("{name}: manifest path is not UTF-8"))?;
    let bytes = crate::deploy_manifest::stamp::committed_blob(repo, sha, path)
        .map_err(|error| format!("{name}: {error}"))?
        .ok_or_else(|| format!("{name}: source {path} is missing from the release"))?;
    let content = std::str::from_utf8(&bytes).map_err(|error| format!("{name}: {error}"))?;
    if let Some(token) = crate::deploy_manifest::scan::unit_placeholders(content)
        .find(|token| !matches!(*token, "@ROOT@" | "@PYTHON@"))
    {
        return Err(format!("{name}: no rollout substitution for {token}"));
    }
    let is_render = name == "plangraph-render.service";
    if !is_render
        && !content.contains("%h/code/plangraph")
        && !content.contains("@ROOT@")
        && !content.contains("@PYTHON@")
    {
        return atomic::write(destination, &bytes).map_err(|error| format!("{name}: {error}"));
    }
    let mut content = unit_templates::render(content, repo, python)
        .map_err(|error| format!("{name}: {error}"))?;
    if is_render {
        let root = unit_templates::unit_path(repo)?;
        let state = unit_templates::unit_path(
            render_state.ok_or("render activation lacks a pinned state path")?,
        )?;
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
    systemctl(repo, &["daemon-reload"])
}

/// Invoke the local user manager without a shell.
pub(super) fn systemctl(repo: &Path, args: &[&str]) -> Result<(), String> {
    let argv: Vec<_> = std::iter::once("--user")
        .chain(args.iter().copied())
        .collect();
    command(repo, OsStr::new("systemctl"), &argv).map(|_| ())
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
