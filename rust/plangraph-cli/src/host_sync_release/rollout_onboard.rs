//! Enroll the local registry host and install the tracked rollout schedule.
use super::{default_non_release_health_units, health_checks, state_path, Config};
use crate::{atomic, deploy_manifest::stamp::committed_blob, site};
use pg_worker_core::{host_command, hosts::HostRegistry, redact::redact};
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const UNITS: [&str; 2] = ["plangraph-host-sync.service", "plangraph-host-sync.timer"];
const PROFILE: &str = "host-sync";

/// Enroll an already-provisioned reader and schedule this host's releases.
pub(super) fn run(args: &[OsString]) -> i32 {
    let env = super::super::Env::from_process();
    let result = match (env.home.as_deref(), args) {
        (Some(home), [] | [_]) => {
            let directory = super::cli::default_config(&env, home);
            let directory = directory.parent().expect("config has a parent");
            let registry = args
                .first()
                .map_or_else(|| directory.join("hosts.json"), PathBuf::from);
            onboard(home, directory, &registry)
        }
        _ => Err("usage: host-sync onboard [REGISTRY] (HOME is required)".into()),
    };
    match result {
        Ok(host) => {
            println!("OK host-sync onboard {host}");
            0
        }
        Err(error) => {
            eprintln!("FAIL host-sync onboard: {}", redact(&error));
            1
        }
    }
}

/// Resolve the host's private settings and validate the files before enabling the timer.
fn onboard(home: &Path, directory: &Path, registry_path: &Path) -> Result<String, String> {
    let registry_path = registry_path
        .canonicalize()
        .map_err(|error| format!("host registry: {error}"))?;
    let registry =
        HostRegistry::load(&registry_path).map_err(|error| format!("host registry: {error}"))?;
    let host = registry.self_host();
    let project = host
        .repos
        .get("plangraph")
        .ok_or("registry self lacks repos.plangraph")?;
    let required = |key: &str| {
        host.env
            .get(key)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("registry self lacks env.{key}"))
    };
    let home_path = |value: &str| site::host_profile::expand_home(home, value);
    let repo = home_path(&project.root);
    let token = home_path(required("PG_TOKEN_FILE")?);
    private_token(&token)?;
    let url = required("PG_URL")?;
    let principal = required("PLANGRAPH_KEEPER_READER")?;
    let binary = super::binary_dir(home).join(super::super::executable("plangraph"));
    let cli = path_text(&binary)?.to_owned();
    let mut config = Config {
        repo,
        shared_state: state_path(home).join("host-sync-shared"),
        github_repo: required("PLANGRAPH_GITHUB_REPO")?.clone(),
        host: host.id.clone(),
        canary: host.id.clone(),
        whoami: [cli.as_str(), "keeper", "--as", PROFILE, "--json", "whoami"]
            .map(str::to_owned)
            .to_vec(),
        keeper_principal: Some(principal.clone()),
        spawn: [
            "python3",
            "-m",
            "plangraph.spawner.cli",
            "spawn",
            "--dry-run",
        ]
        .map(str::to_owned)
        .to_vec(),
        units: host
            .env
            .get("PLANGRAPH_HOST_SYNC_UNITS")
            .into_iter()
            .flat_map(|value| value.split_whitespace())
            .map(str::to_owned)
            .collect(),
        non_release_health_units: default_non_release_health_units(),
        with_keeper_backup: false,
        build_host: None,
    };
    config.validate()?;
    let site_path = site::config::path(home);
    let site = site_document(&site_path, &config.repo, &registry_path, url, &token)?;
    let site_check =
        site::config::SiteConfig::parse(&site).map_err(|_| "generated site.toml rejected")?;
    let legacy = host
        .env
        .get("PLANGRAPH_HOST_SYNC_LEGACY_SCRIPT")
        .map(|value| home_path(value));
    let placement = pg_worker_core::cargo_build_target::preview_registry(&registry_path, home)
        .map_err(|error| format!("Cargo target: {error}"))?;
    if host.wsl_distro.is_some() && placement.mount.is_none() {
        return Err("cargo-target-mismatch: WSL requires a configured build drive".into());
    }
    let target = placement.primary;
    for key in ["CARGO_TARGET_DIR", "PLANGRAPH_CARGO_TARGET_DIR"] {
        if host
            .env
            .get(key)
            .is_some_and(|value| home_path(value) != target)
        {
            return Err(format!(
                "cargo-target-mismatch: {key} must match the selected build primary {}",
                target.display()
            ));
        }
    }
    let env = unit_environment(
        &target,
        &site_path,
        &registry_path,
        home,
        host.env.get("PATH").map(String::as_str),
    )?;
    if site_check.keeper.url.as_deref() != Some(url) {
        return Err("site.toml Keeper URL mismatch".into());
    }
    let state = state_path(home);
    fs::create_dir_all(&state).map_err(|error| error.to_string())?;
    let Some(_lock) = super::cycle_lock(&state.join("host-rollout"))? else {
        return Err("another local rollout is running".into());
    };
    fs::create_dir_all(directory).map_err(|error| format!("host configuration: {error}"))?;
    let rollout_path = directory.join("host-sync.json");
    if rollout_path
        .try_exists()
        .map_err(|error| error.to_string())?
    {
        let previous: Config = super::cli::read_config(&rollout_path)
            .map_err(|error| format!("existing host-sync.json: {error}"))?;
        if !host.env.contains_key("PLANGRAPH_HOST_SYNC_UNITS") {
            config.units = previous.units;
        }
        config.non_release_health_units = previous.non_release_health_units;
        config.with_keeper_backup = previous.with_keeper_backup;
        config.build_host = previous.build_host;
        config.validate()?;
    }
    let unit_dir = super::restore::unit_dir(home);
    fs::create_dir_all(&unit_dir).map_err(|error| error.to_string())?;
    let head =
        super::git(&config.repo, &["rev-parse", "HEAD"]).map_err(|error| error.to_string())?;
    let unit_bytes = UNITS.map(|name| {
        committed_blob(&config.repo, &head, &format!("deploy/systemd/{name}"))
            .map_err(|error| format!("{name}: {error}"))?
            .ok_or_else(|| format!("{name}: tracked source missing"))
    });
    let [service, timer] = unit_bytes;
    let definitions = [service?, timer?];
    verify_reader(&config, directory, &site, principal)?;
    let backup = directory.join("host-sync-backup");
    fs::create_dir_all(&backup).map_err(|error| error.to_string())?;
    for name in UNITS {
        backup_file(&unit_dir.join(name), &backup.join(name))?;
    }
    let legacy = legacy.unwrap_or_else(|| super::binary_dir(home).join("plangraph-host-sync"));
    backup_file(&legacy, &backup.join("legacy-host-sync"))?;
    fs::create_dir_all(&config.shared_state).map_err(|error| format!("shared_state: {error}"))?;
    config.repo = config
        .repo
        .canonicalize()
        .map_err(|error| format!("repo: {error}"))?;
    let rollout =
        serde_json::to_vec_pretty(&config).map_err(|error| format!("host-sync.json: {error}"))?;
    let files = [
        (site_path, site.as_bytes()),
        (rollout_path, rollout.as_slice()),
        (directory.join("host-sync.env"), env.as_bytes()),
        (unit_dir.join(UNITS[0]), definitions[0].as_slice()),
        (unit_dir.join(UNITS[1]), definitions[1].as_slice()),
    ];
    for (path, bytes) in &files {
        fs::create_dir_all(path.parent().expect("onboarding files have parents"))
            .and_then(|()| atomic::write(path, bytes))
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    for (path, bytes) in &files {
        if fs::read(path).as_deref().ok() != Some(*bytes) {
            return Err(format!("{}: readback mismatch", path.display()));
        }
    }
    super::units::reload(&config.repo)?;
    for args in [
        ["enable", "--now"],
        ["is-enabled", "--quiet"],
        ["is-active", "--quiet"],
    ] {
        health_checks::command(
            &config.repo,
            OsStr::new("systemctl"),
            &["--user", args[0], args[1], UNITS[1]],
        )
        .map_err(|error| format!("{} {}: {error}", UNITS[1], args[0]))?;
    }
    Ok(host.id.clone())
}

/// Check the sole credential file without logging its contents or admitting a symlink.
fn private_token(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::symlink_metadata(path).map_err(|_| "PG_TOKEN_FILE is unavailable")?;
    if !path.is_absolute() || !meta.is_file() || meta.len() == 0 {
        return Err("PG_TOKEN_FILE must be a nonempty absolute regular file".into());
    }
    #[cfg(unix)]
    if meta.permissions().mode() & 0o777 != 0o600 {
        return Err("PG_TOKEN_FILE must have mode 0600".into());
    }
    Ok(())
}

/// Retain the first known legacy version, even when onboarding is retried.
fn backup_file(source: &Path, destination: &Path) -> Result<(), String> {
    if destination
        .try_exists()
        .map_err(|error| error.to_string())?
    {
        return Ok(());
    }
    atomic::regular(source).map_err(|error| format!("{}: {error}", source.display()))?;
    match fs::read(source) {
        Ok(data) => atomic::write(destination, &data)
            .map_err(|error| format!("{}: {error}", destination.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", source.display())),
    }
}

/// Merge Keeper and checkout settings into the existing private site configuration.
fn site_document(
    path: &Path,
    repo: &Path,
    registry: &Path,
    url: &str,
    token: &Path,
) -> Result<String, String> {
    let mut doc = match fs::read_to_string(path) {
        Ok(text) => text
            .parse::<toml::Table>()
            .map_err(|_| "site.toml invalid")?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => toml::Table::new(),
        Err(_) => return Err("site.toml unreadable".into()),
    };
    let paths = section(&mut doc, "paths")?;
    paths.insert("checkout".into(), path_text(repo)?.into());
    paths.insert("hosts".into(), path_text(registry)?.into());
    let keeper = section(&mut doc, "keeper")?;
    keeper.insert("url".into(), url.into());
    let profile = section(section(keeper, "profiles")?, PROFILE)?;
    profile.insert("token_file".into(), path_text(token)?.into());
    profile.insert("url".into(), url.into());
    toml::to_string(&doc).map_err(|_| "site.toml could not be encoded".into())
}

/// Find or add a required table without discarding a conflicting value.
fn section<'a>(doc: &'a mut toml::Table, key: &str) -> Result<&'a mut toml::Table, String> {
    doc.entry(key.to_owned())
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .ok_or_else(|| format!("site.toml {key} must be a table"))
}

/// Admit only absolute paths when writing host-specific unit and site configuration.
fn path_text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .filter(|_| path.is_absolute())
        .ok_or_else(|| "onboard requires absolute UTF-8 paths".into())
}

/// Encode the release build paths and a PATH that finds the local systemd user's tools.
fn unit_environment(
    target: &Path,
    site: &Path,
    registry: &Path,
    home: &Path,
    path: Option<&str>,
) -> Result<String, String> {
    let target = path_text(target)?;
    let default_path = format!(
        "{}/.local/bin:{}/.cargo/bin:/usr/local/bin:/usr/bin:/bin",
        path_text(home)?,
        path_text(home)?
    );
    let mut env = String::new();
    for (key, value) in [
        ("CARGO_TARGET_DIR", target),
        ("PLANGRAPH_CARGO_TARGET_DIR", target),
        (
            pg_worker_core::cargo_build_target::HOST_REGISTRY,
            path_text(registry)?,
        ),
        ("PLANGRAPH_SITE_CONFIG", path_text(site)?),
        ("PATH", path.unwrap_or(&default_path)),
    ] {
        if value.chars().any(char::is_control) || value.contains(['"', '\\', '`', '$']) {
            return Err(format!(
                "{key}: value cannot be represented in host-sync.env"
            ));
        }
        env.push_str(&format!("{key}=\"{value}\"\n"));
    }
    Ok(env)
}

/// Validate the expected Keeper reader against a private staged site document.
fn verify_reader(
    config: &Config,
    directory: &Path,
    site: &str,
    principal: &str,
) -> Result<(), String> {
    use std::io::Write;
    let mut staged =
        tempfile::NamedTempFile::new_in(directory).map_err(|_| "staging site.toml failed")?;
    staged
        .write_all(site.as_bytes())
        .map_err(|_| "staging site.toml failed")?;
    let output = host_command::capture(
        Command::new(&config.whoami[0])
            .args(&config.whoami[1..])
            .current_dir(&config.repo)
            .env(site::config::ENV_VAR, staged.path()),
        Duration::from_secs(30),
    )
    .map_err(|_| "Keeper whoami did not complete")?;
    if !output.status.success() {
        return Err("Keeper whoami failed for the configured reader".into());
    }
    health_checks::verify_reader(&output.stdout, principal)
}
