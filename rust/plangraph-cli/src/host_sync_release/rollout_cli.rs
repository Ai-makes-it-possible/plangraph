//! Host rollout command dispatch and per-cycle output.
use super::super::{object_id, Env};
use super::{markers, oversight, redact, Config, Cycle};
use crate::setup::wsl_interop::{self, Status};
use std::{
    ffi::OsString,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

/// Resolve the host-local policy shared by the timer and readback.
pub(super) fn policy_path(home: &Path, xdg_config: Option<&Path>) -> PathBuf {
    xdg_config
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.join(".config"))
        .join("plangraph/host-sync.json")
}

/// Dispatch release cycles and operator overrides.
pub(in crate::host_sync) fn run(args: &[OsString]) -> i32 {
    match args {
        [verb, rest @ ..] if verb == "run" => {
            run_cycle(rest, &Env::from_process(), wsl_interop::current, |line| {
                eprintln!("{line}");
            })
        }
        [verb, rest @ ..] if verb == "--clear-bad" => clear_bad(rest),
        _ => 2,
    }
}

/// Read the configured rollout policy, including the store shared with the fleet.
fn read_config(path: &Path) -> io::Result<Config> {
    File::open(path).and_then(|file| serde_json::from_reader(file).map_err(io::Error::other))
}

/// A locally verified release receipt and the files that pin its activation.
pub(crate) struct AcceptanceReceipt {
    pub id: String,
    pub activated_at_ms: u64,
    revision: String,
    marker: PathBuf,
    stamp: PathBuf,
    published: u64,
    installed: u64,
    lock: PathBuf,
}

impl AcceptanceReceipt {
    /// Recheck only small publication files while Keeper holds the write lock.
    pub fn current(&self) -> bool {
        let Ok(lock) = File::open(&self.lock) else {
            return false;
        };
        lock.try_lock_shared().is_ok()
            && modified(&self.stamp) == Some(self.installed)
            && modified(&self.marker) == Some(self.published)
            && fs::read_to_string(&self.marker).ok().as_deref() == Some(&self.revision)
    }
}

fn modified(path: &Path) -> Option<u64> {
    super::super::restart_plan::modified_ms(&File::open(path).ok()?).ok()
}

/// Read the host's release policy using the same location as the timer.
pub(super) fn configured_rollout(home: &Path) -> io::Result<Config> {
    let env = Env::from_process();
    read_config(&policy_path(home, env.xdg_config_home.as_deref()))
}

/// Bind an authenticated local fleet receipt to the published activation that produced it.
pub(crate) fn acceptance_receipt(
    repository: &str,
    computer: &str,
    receipt: &serde_json::Value,
) -> Option<AcceptanceReceipt> {
    let env = Env::from_process();
    let home = env.home.as_deref()?;
    let config = configured_rollout(home).ok()?;
    if !config.github_repo.eq_ignore_ascii_case(repository) || config.host != computer {
        return None;
    }
    let revision = receipt["revision"].as_str().filter(|sha| object_id(sha))?;
    let installed = receipt["installed_at_ms"].as_u64()?;
    let marker = config
        .shared_dir()
        .join(format!("{revision}.{computer}.good"));
    let published = modified(&marker)?;
    let state = super::super::state_path(home);
    let mut stamps = [false, true]
        .map(|keeper| super::super::stamp_path(&state, keeper))
        .into_iter()
        .filter(|stamp| modified(stamp) == Some(installed));
    let stamp = stamps.next()?;
    if stamps.next().is_some() {
        return None;
    }
    let observed = AcceptanceReceipt {
        id: super::super::acceptance::activation_id(published, installed),
        activated_at_ms: published.max(installed),
        revision: revision.into(),
        marker,
        stamp,
        published,
        installed,
        lock: state.join("release-install.lock"),
    };
    observed.current().then_some(observed)
}

/// Run due checks for a single item on the current, independently verified installation.
pub(crate) fn run_acceptance(item: &crate::close_proof::Item<'_>) -> Result<usize, String> {
    let env = Env::from_process();
    let home = env.home.as_deref().ok_or("HOME is not set")?;
    let mut config = configured_rollout(home).map_err(|_| "host-sync policy is unreadable")?;
    config.validate()?;
    config.with_keeper_backup = super::super::keeper_backup(home, config.keeper_backup_policy)?;
    let revision = super::super::git(&config.repo, &["rev-parse", "HEAD"])
        .map_err(|_| "current checkout revision is unavailable")?;
    let receipt = super::super::readback(
        &config.repo,
        &revision,
        home,
        config.with_keeper_backup,
        super::super::Readback::Artifacts,
    )
    .map_err(|_| "current release receipt is unavailable")?;
    super::super::acceptance::tick(
        home,
        &config.repo,
        &config.shared_dir(),
        &config.github_repo,
        &config.host,
        &receipt,
        Some(item),
    )
}

/// Validate the override arguments before opening any rollout state.
fn clear_bad(args: &[OsString]) -> i32 {
    let parsed = match args {
        [repo, head, flag, reason, config @ ..]
            if flag == "--reason" && !repo.is_empty() && config.len() <= 1 =>
        {
            head.to_str()
                .filter(|head| object_id(head))
                .zip(
                    reason
                        .to_str()
                        .map(str::trim)
                        .filter(|reason| !reason.is_empty()),
                )
                .map(|(head, reason)| (Path::new(repo), head, reason, config.first()))
        }
        _ => None,
    };
    let Some((repo, head, reason, config_path)) = parsed else {
        eprintln!("usage: host-sync --clear-bad REPO FULL_HEAD --reason TEXT [CONFIG]");
        return 2;
    };
    let env = Env::from_process();
    let Some(home) = &env.home else {
        eprintln!("FAIL host-sync configuration: HOME is not set");
        return 2;
    };
    let path = config_path.map_or_else(
        || policy_path(home, env.xdg_config_home.as_deref()),
        PathBuf::from,
    );
    let result = read_config(&path)
        .map_err(|error| format!("configuration: {error}"))
        .and_then(|config| markers::clear(&config, repo, head, reason));
    match result {
        Ok(()) => {
            println!("Cleared host-sync health markers for {head}");
            0
        }
        Err(error) => {
            eprintln!("FAIL host-sync clear-bad: {}", redact::redact(&error));
            1
        }
    }
}

/// Run one timer cycle with the local rollout policy or an explicit config.
fn run_cycle(
    args: &[OsString],
    env: &Env,
    interop: impl FnOnce() -> Status,
    warn: impl FnOnce(String),
) -> i32 {
    let Some(home) = &env.home else {
        eprintln!("FAIL host-sync configuration: HOME is not set");
        return 2;
    };
    let (dry_run, path) = match args {
        [] => (false, None),
        [flag] if flag == "--dry-run" => (true, None),
        [path] if !path.to_string_lossy().starts_with("--") => (false, Some(path)),
        [flag, path] if flag == "--dry-run" && !path.to_string_lossy().starts_with("--") => {
            (true, Some(path))
        }
        [path, flag] if flag == "--dry-run" && !path.to_string_lossy().starts_with("--") => {
            (true, Some(path))
        }
        _ => {
            eprintln!("usage: host-sync run [--dry-run] [CONFIG]");
            return 2;
        }
    };
    let path = path.map_or_else(
        || policy_path(home, env.xdg_config_home.as_deref()),
        PathBuf::from,
    );
    if dry_run {
        println!("DRY-RUN configuration {}", path.display());
    }
    let config = read_config(&path)
        .map_err(|error| error.to_string())
        .and_then(|mut config| {
            config.with_keeper_backup =
                super::super::keeper_backup(home, config.keeper_backup_policy)?;
            Ok(config)
        });
    let config = match config {
        Ok(config) => config,
        Err(error) => {
            eprintln!("FAIL host-sync configuration: {error}");
            if !dry_run {
                if let Err(error) = oversight::release_failure(
                    home,
                    env.host_name.as_deref().unwrap_or("local"),
                    "unknown",
                    "configuration",
                    &error,
                ) {
                    super::inbox_missed("configuration", &error);
                }
            }
            return 1;
        }
    };
    if let Some(line) = crate::host_sync::wsl_interop_warning(interop(), || &config.host) {
        warn(line);
    }
    let mut cycle = Cycle {
        unit_health: Default::default(),
        config: &config,
        home,
        sha: "unknown".into(),
        step: "configuration",
        dry_run,
    };
    let code = match cycle.run() {
        Ok(Some(release)) => {
            println!("at {} installed {release}", cycle.sha);
            0
        }
        Ok(None) => 0,
        Err(error) => {
            if dry_run {
                eprintln!(
                    "FAIL dry-run {}: {}",
                    cycle.step,
                    super::redact::redact(&error)
                );
            } else {
                cycle.finding(cycle.step, &error);
            }
            1
        }
    };
    code.max(cycle.sweep_services())
}

impl Cycle<'_> {
    /// Check what runs, also after a run that installed nothing. Every host lists replaced files,
    /// finishes an interrupted spawner switch and checks the spawner; only one that opts in restarts
    /// what runs a replaced file.
    fn sweep_services(&mut self) -> i32 {
        #[cfg(target_os = "linux")]
        let opted_in = std::env::var("PLANGRAPH_RESTART_STALE_SERVICES").is_ok_and(|v| v == "1");
        #[cfg(target_os = "linux")]
        if self.config.validate().is_ok() {
            let sweep = |dry_run| {
                let (repo, host) = (&self.config.repo, &self.config.host);
                super::super::live_services::sweep(repo, self.home, host, dry_run, opted_in)
            };
            // A dry run only reads, so it takes no lock.
            let mut _held = None;
            let swept = if self.dry_run {
                sweep(true)
            } else {
                let state = super::super::state_path(self.home);
                match self.lock(&state, "host-rollout") {
                    // Another rollout on this host sweeps when it ends.
                    Ok((false, _)) => Ok(false),
                    Ok((true, lock)) => {
                        // Held until the result is written, so an older one cannot follow it.
                        _held = lock;
                        sweep(false)
                    }
                    Err(error) => Err(error),
                }
            };
            match swept {
                Ok(checked) => {
                    if checked && !self.dry_run {
                        self.installed_live(None);
                    }
                }
                Err(error) => {
                    if self.dry_run {
                        eprintln!("FAIL dry-run installed-not-live: {error}");
                    } else {
                        self.installed_live(Some(&error));
                    }
                    return 1;
                }
            }
        }
        0
    }

    /// Open one finding while what is installed is not what runs; a passing run closes it.
    #[cfg(target_os = "linux")]
    fn installed_live(&self, error: Option<&str>) {
        let error = error.map(super::redact::redact);
        let host = &self.config.host;
        if let Some(error) = &error {
            eprintln!(
                "FAIL host-sync {host} {} installed-not-live: {error}",
                self.sha
            );
        }
        if let Err(error) = oversight::installed_live(self.home, host, &self.sha, error.as_deref())
        {
            eprintln!("FAIL host-sync inbox: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rollout warns once using its policy host before running the remaining checks.
    #[test]
    fn rollout_warns_for_missing_wsl_interop() {
        let home = tempfile::tempdir().unwrap();
        let policy = home.path().join("host-sync.json");
        std::fs::write(
            &policy,
            serde_json::json!({
                "repo": home.path(),
                "shared_state": home.path(),
                "github_repo": "example/repo",
                "host": "rollout-fixture",
                "whoami": ["whoami"],
                "spawn": ["--dry-run"]
            })
            .to_string(),
        )
        .unwrap();
        let env = Env {
            home: Some(home.path().to_path_buf()),
            host_name: Some("process-fixture".into()),
            xdg_config_home: None,
            pg_data_dir: None,
            path: None,
        };
        let mut warnings = Vec::new();
        let code = run_cycle(
            &["--dry-run".into(), policy.into_os_string()],
            &env,
            || Status::Missing,
            |line| warnings.push(line),
        );
        // The fixture lacks a canary, so the cycle still fails its policy check.
        assert_eq!(code, 1);
        assert_eq!(
            warnings,
            [
                r#"WARN host-sync rollout-fixture WSLInterop missing. Run sudo "$(command -v plangraph)" setup apply --component wsl-interop"#
            ]
        );
    }
}
