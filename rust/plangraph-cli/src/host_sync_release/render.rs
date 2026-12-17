//! Migrate the installed renderer inside the gated rollout transaction.
use super::restore::Snapshot;
use crate::atomic;
use crate::host_sync::unit_env;
use pg_worker_core::{host_command, remote_steps::parse_env_file};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub(super) const SERVICE: &str = "plangraph-render.service";
const TRUSTED: &str = "PLANGRAPH_TRUSTED_SRC";
const SOURCES: &[&str] = &[
    "plangraph/__init__.py",
    "plangraph/_loaded_identity.py",
    "plangraph/views.py",
    "plangraph/views_graph.py",
    "plangraph/live_follow.py",
];

/// Install trusted gate code from the selected release and deactivate superseded start commands.
pub(super) fn install(
    snapshot: &mut Snapshot,
    repo: &Path,
    revision: &str,
    home: &Path,
    units: &Path,
) -> Result<(), String> {
    let config = home.join(".config/plangraph");
    let env = config.join("render.env");
    atomic::regular(&env).map_err(|e| format!("render.env: {e}"))?;
    let original = fs::read_to_string(&env).map_err(|e| format!("render.env: {e}"))?;
    let settings = parse_env_file(&original).map_err(|e| format!("render.env: {e}"))?;
    let required = |key: &str| {
        settings
            .iter()
            .rev()
            .find_map(|(name, value)| (name == key).then_some(value.as_str()))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("render.env: {key} is required"))
    };
    for key in ["PG_TOKEN_FILE", "PLANGRAPH_GH_TOKEN_FILE", "PLANGRAPH_REPO"] {
        required(key)?;
    }
    let live = existing_directory(required("PLANGRAPH_LIVE_TREE")?)?;
    let out = existing_directory(required("PLANGRAPH_OUT")?)?;
    let config = config.canonicalize().map_err(|e| e.to_string())?;
    if config.starts_with(&live) || config.starts_with(&out) {
        return Err(
            "render trusted source must be outside the live checkout and page output".into(),
        );
    }
    let trusted = config.join("render-trusted").join(revision).join("src");
    let overrides = start_overrides(&units.join(format!("{SERVICE}.d")))?;
    for dir in [
        config.join("render-trusted"),
        config.join("render-trusted").join(revision),
        trusted.clone(),
        trusted.join("plangraph"),
    ] {
        pg_worker_core::run::record_io::ensure_private_dir(&dir).map_err(|e| e.to_string())?;
        if dir.canonicalize().map_err(|e| e.to_string())? != dir {
            return Err("render trusted source contains a symlink".into());
        }
    }
    let paths: Vec<_> = [env.clone()]
        .into_iter()
        .chain(SOURCES.iter().map(|name| trusted.join(name)))
        .chain(
            overrides
                .iter()
                .flat_map(|(active, saved)| [active.clone(), saved.clone()]),
        )
        .collect();
    snapshot.capture_paths(&paths)?;
    for name in SOURCES {
        let source = format!("{revision}:src/{name}");
        let bytes = host_command::output(
            Command::new("git")
                .current_dir(repo)
                .args(["show", &source]),
            Duration::from_secs(15),
        )
        .map_err(|e| format!("read trusted render source {name}: {e}"))?;
        atomic::write(&trusted.join(name), &bytes).map_err(|e| e.to_string())?;
    }
    let prefix = format!("{TRUSTED}=");
    let mut updated = original
        .split_inclusive('\n')
        .filter(|line| {
            let line = line.trim_start();
            !line
                .strip_prefix("export ")
                .unwrap_or(line)
                .trim_start()
                .starts_with(&prefix)
        })
        .collect::<String>();
    if !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(&unit_env::assignment(TRUSTED, &trusted).map_err(|e| e.to_string())?);
    atomic::write_keeping_permissions(&env, updated.as_bytes()).map_err(|e| e.to_string())?;
    for (active, saved) in overrides {
        atomic::copy(&active, &saved).map_err(|e| e.to_string())?;
        fs::remove_file(&active).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Ensure the configured live checkout and output can be resolved before migration.
fn existing_directory(value: &str) -> Result<PathBuf, String> {
    let path = Path::new(value);
    if !path.is_absolute() || !path.is_dir() {
        return Err(
            "render.env: live checkout and output must be existing absolute directories".into(),
        );
    }
    path.canonicalize().map_err(|e| e.to_string())
}

/// Back up only active drop-ins which replace a render start command.
fn start_overrides(dir: &Path) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let mut pairs = Vec::new();
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => (),
        Ok(_) => return Err("render drop-in path must be a directory".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(pairs),
        Err(e) => return Err(e.to_string()),
    }
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let active = entry.map_err(|e| e.to_string())?.path();
        if active.extension().and_then(|s| s.to_str()) != Some("conf") {
            continue;
        }
        atomic::regular(&active).map_err(|e| e.to_string())?;
        let contents = fs::read_to_string(&active).map_err(|e| e.to_string())?;
        if contents
            .lines()
            .filter_map(|line| line.split_once('='))
            .any(|(key, _)| matches!(key.trim(), "ExecStart" | "ExecStartPost"))
        {
            let saved = active.with_extension("conf.backup");
            match saved.symlink_metadata() {
                Ok(_) => return Err("render override already has a backup".into()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.to_string()),
            }
            pairs.push((active, saved));
        }
    }
    Ok(pairs)
}

/// Run the migrated unit before the rollout records an activation.
pub(super) fn restart(repo: &Path) -> Result<(), String> {
    host_command::output(
        Command::new("systemctl")
            .current_dir(repo)
            .args(["--user", "restart", SERVICE]),
        Duration::from_secs(120),
    )
    .map_err(|e| format!("{SERVICE} restart failed: {e}"))?;
    println!("render service: {SERVICE} restarted");
    Ok(())
}
