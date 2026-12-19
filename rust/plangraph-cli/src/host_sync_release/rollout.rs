//! Gate and activate the exact landed release on one host.
use super::refresh_main::verify_current;
use super::{
    binary_dir, git, install_with, plan, readback,
    rollout_artifacts::{BuildHost, BuildRelease},
    stamp_path, state_path, InstallHost,
};
use crate::{atomic, ci_watch::github::Gh, oversight};
use pg_worker_core::redact;
use preflight::UnitBaseline;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

#[path = "rollout_candidate.rs"]
mod candidate;
#[path = "rollout_cli.rs"]
mod cli;
#[path = "rollout_drop_ins.rs"]
mod drop_ins;
#[path = "rollout_health.rs"]
mod health_checks;
#[path = "rollout_markers.rs"]
mod markers;
#[path = "rollout_onboard.rs"]
mod onboard;
#[path = "rollout_preflight.rs"]
mod preflight;
#[path = "rollout_preview.rs"]
mod preview;
#[path = "rollout_restore.rs"]
mod restore;
#[path = "rollout_revert.rs"]
mod revert;
#[path = "rollout_units.rs"]
mod units;
pub(in crate::host_sync) use cli::run;

/// Check an enrolled host's exact marker against its registry identity and aliases.
pub(super) fn fleet_marker(
    repo: &Path,
    home: &Path,
    sha: &str,
    names: &str,
) -> io::Result<Option<String>> {
    let env = super::Env::from_process();
    let config = match cli::read_config(&cli::default_config(&env, home)) {
        Ok(config) => config,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    config.validate().map_err(io::Error::other)?;
    if config.repo.canonicalize()? != repo.canonicalize()? {
        return Err(io::Error::other(
            "fleet receipt checkout differs from host-sync.json",
        ));
    }
    let mut names: Vec<_> = names.split(',').filter(|name| receipt_name(name)).collect();
    if !names
        .iter()
        .any(|name| name.eq_ignore_ascii_case(&config.host))
    {
        return Err(io::Error::other(
            "rollout host is absent from the registry identity and aliases",
        ));
    }
    names.insert(0, &config.host);
    let shared = config.shared().map_err(io::Error::other)?;
    for name in names {
        if receipt(&shared, sha, name).map_err(io::Error::other)? {
            return Ok(Some(name.to_owned()));
        }
    }
    Ok(None)
}

/// Validate a host id before using it as a rollout marker key or remote argument.
pub(super) fn receipt_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['.', '-'])
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Config {
    repo: PathBuf,
    shared_state: PathBuf,
    github_repo: String,
    host: String,
    canary: String,
    whoami: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    keeper_principal: Option<String>,
    spawn: Vec<String>,
    #[serde(default)]
    units: Vec<String>,
    #[serde(default = "default_non_release_health_units")]
    non_release_health_units: Vec<String>,
    #[serde(default)]
    with_keeper_backup: bool,
    build_host: Option<BuildHost>,
}

/// Leave provider liveness failures to the scheduled probe and Oversight.
fn default_non_release_health_units() -> Vec<String> {
    vec!["plangraph-review-probe.service".into()]
}

impl Config {
    /// Require explicit fleet identity, a mounted receipt store, and safe health probes.
    fn validate(&self) -> Result<(), String> {
        if !self.repo.is_absolute() || !self.shared_state.is_absolute() {
            return Err("repo and shared_state must be absolute paths".into());
        }
        if self
            .build_host
            .as_ref()
            .is_some_and(|host| !host.state_dir.is_absolute() || !host.bin_dir.is_absolute())
        {
            return Err("build_host state_dir and bin_dir must be absolute paths".into());
        }
        let slug_words = self.github_repo.split('/').collect::<Vec<_>>();
        if !receipt_name(&self.host)
            || !receipt_name(&self.canary)
            || slug_words.len() != 2
            || !slug_words.iter().all(|word| receipt_name(word))
        {
            return Err("invalid host, canary or GitHub repository identifier".into());
        }
        if self.whoami.first().is_none_or(String::is_empty)
            || !self.whoami.iter().any(|arg| arg == "whoami")
            || self.spawn.first().is_none_or(String::is_empty)
            || !self.spawn.iter().any(|arg| arg == "--dry-run")
        {
            return Err("health argv must include keeper whoami and spawn --dry-run".into());
        }
        if self.units.iter().any(|unit| !units::valid(unit)) {
            return Err("rollout units must be release services or timers".into());
        }
        Ok(())
    }

    /// Locate the repository's namespace in the mounted fleet state.
    fn shared(&self) -> Result<PathBuf, String> {
        if !self.shared_state.is_dir() {
            return Err("the configured shared_state directory is unavailable".into());
        }
        Ok(self.shared_state.join(self.github_repo.replace('/', "~")))
    }
}

struct Cycle<'a> {
    config: &'a Config,
    home: &'a Path,
    sha: String,
    step: &'static str,
    dry_run: bool,
}

impl Cycle<'_> {
    /// Check freshness after publishing the healthy activation receipt.
    fn finish_cycle(&mut self, receipt: &serde_json::Value) -> Result<Option<String>, String> {
        self.step = "freshness";
        if self.dry_run {
            self.trace(
                "PLAN freshness",
                format!("verify HEAD and refreshed origin/main match {}", self.sha),
            );
            self.trace("PLAN clear-findings", &self.config.host);
            return Ok(None);
        }
        verify_current(&self.config.repo, &self.sha).map_err(|e| e.to_string())?;
        let reader_current = receipt["process_reader_current"] == true;
        if let Err(error) =
            oversight::release_recovered(self.home, &self.config.host, reader_current)
        {
            eprintln!("FAIL host-sync inbox: {error}");
        }
        tree(receipt).map(Some)
    }

    /// Apply the release using the established installer and check what the unit will run.
    fn activate(
        &mut self,
        snapshot: &mut restore::Snapshot,
        bin: &Path,
        source: Option<BuildRelease<'_>>,
    ) -> Result<serde_json::Value, String> {
        let config = self.config;
        let repo = &config.repo;
        self.step = "advance";
        git(repo, &["merge", "--ff-only", &self.sha]).map_err(|e| e.to_string())?;
        self.step = "checkout-freshness";
        preflight::verify_activation_checkout(repo, &self.sha)?;
        self.step = "install";
        let (names, failed_before) = install_with(
            repo,
            &InstallHost::local(self.home, &config.host),
            config.with_keeper_backup,
            plan::plan,
            source.as_ref(),
            |binaries| {
                snapshot
                    .capture_binaries(bin, binaries)
                    .map_err(io::Error::other)?;
                UnitBaseline::capture(repo).map_err(io::Error::other)
            },
        )
        .map_err(|e| e.to_string())?;
        drop(source);
        self.step = "candidate-activation";
        let release = candidate::activate(config, self.home, &self.sha, &names, snapshot).map_err(
            |failure| {
                self.step = failure.step.label();
                failure.error
            },
        )?;
        self.step = "failed-units-after";
        let newly_failed = failed_before.newly_failed(repo, &config.non_release_health_units)?;
        if !newly_failed.is_empty() {
            self.step = "newly-failed-units";
            return Err(format!("units newly failed: {}", newly_failed.join(", ")));
        }
        Ok(release)
    }

    /// Restore a cycle that never published its receipt before evaluating another release.
    fn recover(&mut self, pending: &Path, shared: &Path) -> Result<(), String> {
        self.step = "recovery";
        let Some(snapshot) = restore::Snapshot::load(pending)? else {
            self.trace(
                "OK recovery",
                format!("no journal at {}", pending.display()),
            );
            return Ok(());
        };
        self.sha = snapshot.sha().into();
        if receipt(shared, &self.sha, &self.config.host)? {
            return if self.dry_run {
                self.trace(
                    "PLAN recovery",
                    format!("retire published journal {}", pending.display()),
                );
                Ok(())
            } else {
                snapshot.finish()
            };
        }
        let error = "previous rollout stopped before publishing a receipt";
        if self.dry_run {
            self.trace(
                "PLAN recovery",
                format!("restore checkout and files in {}", pending.display()),
            );
        } else {
            self.restore(&snapshot, error);
        }
        Err(error.into())
    }

    /// Record a failed activation and fence only after a previous failed cycle for this head.
    fn fail_install(
        &self,
        snapshot: &restore::Snapshot,
        shared: &Path,
        gh: &mut Gh,
        error: &str,
        prior_good: bool,
    ) {
        let mut fenced = false;
        if prior_good
            && matches!(
                self.step,
                "binary-health" | "keeper-whoami" | "dry-run-spawn" | "newly-failed-units"
            )
        {
            match markers::record_failure(shared, &self.sha, &format!("{}: {error}", self.step)) {
                Ok(bad) => fenced = bad,
                Err(error) => self.finding("record-health-failure", &error),
            }
        }
        self.restore(snapshot, error);
        if fenced {
            if let Err(error) = markers::clear_pending(shared, &self.sha) {
                self.finding("clear-pending", &error);
            }
            self.request_revert(shared, gh);
        }
    }

    /// Reconcile the revert request before leaving an already-fenced release.
    fn request_revert(&self, shared: &Path, gh: &mut Gh) {
        let requested = shared.join(format!("{}.revert-requested", self.sha));
        if let Err(error) = revert::request_once(gh, &self.sha, &requested) {
            self.finding("revert", &error);
        }
    }

    /// Restore the previous installation and retire its local journal after success.
    fn restore(&self, snapshot: &restore::Snapshot, error: &str) {
        let restored = snapshot
            .latest()
            .and_then(|journal| journal.restore(self.config, self.home));
        self.finding(
            "rollback",
            &match &restored {
                Ok(()) => format!("restored previous release after {error}"),
                Err(error) => format!("restore failed: {error}"),
            },
        );
        if restored.is_ok() {
            if let Err(error) = snapshot.finish() {
                self.finding("restore-cleanup", &error);
            }
        }
    }

    /// Deliver one finding per host, revision and failed step.
    fn finding(&self, step: &str, error: &str) {
        let error = redact::redact(error);
        eprintln!(
            "FAIL host-sync {} {} {step}: {error}",
            self.config.host, self.sha
        );
        if let Err(error) =
            oversight::release_failure(self.home, &self.config.host, &self.sha, step, &error)
        {
            eprintln!("FAIL host-sync inbox: {error}");
        }
    }
}

/// Distinguish an occupied lock from an unavailable rollout store.
fn cycle_lock(path: &Path) -> Result<Option<File>, String> {
    match atomic::try_lock(path) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// Report a quiet deferral to the timer without opening an inbox finding.
fn defer(reason: &str) -> Result<Option<String>, String> {
    println!("DEFER host-sync: {reason}");
    Ok(None)
}

/// Read the Rust tree from the verified release receipt.
fn tree(release: &serde_json::Value) -> Result<String, String> {
    release["rust_tree"]
        .as_str()
        .map(str::to_owned)
        .ok_or("release has no Rust tree".into())
}

/// Isolate the per-host receipt for a verified revision.
fn receipt_path(shared: &Path, sha: &str, host: &str) -> PathBuf {
    shared.join(format!("{sha}.{host}.good"))
}

/// Verify the canary or local host published a receipt for this exact revision.
fn receipt(shared: &Path, sha: &str, host: &str) -> Result<bool, String> {
    match fs::read_to_string(receipt_path(shared, sha, host)) {
        Ok(value) => Ok(value == sha),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}
