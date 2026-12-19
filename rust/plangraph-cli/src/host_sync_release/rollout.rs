//! Gate and activate the exact landed release on one host.
use super::{
    binary_dir, git, install_with, plan, readback, rollout_artifacts::BuildRelease, stamp_path,
    state_path,
};
use crate::{atomic, ci_watch::github::Gh, oversight};
use pg_worker_core::redact;
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

#[path = "rollout_health.rs"]
mod health_checks;
#[path = "rollout_mirrors.rs"]
mod mirrors;
#[path = "rollout_restore.rs"]
pub(super) mod restore;
use health_checks::{binary_health, failed_units, health, spawn_health};
#[path = "rollout_cli.rs"]
mod cli;
#[path = "rollout_preflight.rs"]
mod preflight;
#[path = "rollout_preview.rs"]
mod preview;
#[path = "rollout_revert.rs"]
mod revert;
pub(in crate::host_sync) use cli::run;

#[path = "rollout_config.rs"]
mod config;
pub(super) use config::check_mirrors;
use config::Config;

struct Cycle<'a> {
    config: &'a Config,
    home: &'a Path,
    sha: String,
    step: &'static str,
    dry_run: bool,
}

impl Cycle<'_> {
    /// Check freshness and advance the mirrors after the healthy activation receipt.
    fn finish_cycle(&mut self, release: String) -> Result<Option<String>, String> {
        self.step = "freshness";
        if self.dry_run {
            self.preview_finish();
            return Ok(None);
        }
        mirrors::sync(self)?;
        if let Err(error) = oversight::release_recovered(self.home, &self.config.host) {
            eprintln!("FAIL host-sync inbox: {error}");
        }
        Ok(Some(release))
    }

    /// Apply the release using the established installer and check what the unit will run.
    fn activate(
        &mut self,
        snapshot: &mut restore::Snapshot,
        failed_before: &BTreeSet<String>,
        bin: &Path,
        source: Option<BuildRelease<'_>>,
    ) -> Result<String, String> {
        let config = self.config;
        let repo = &config.repo;
        self.step = "install-hooks";
        super::claude_hooks::install(repo, &self.sha, self.home, source.as_ref(), |paths| {
            snapshot.capture_paths(paths).map_err(io::Error::other)
        })
        .map_err(|e| e.to_string())?;
        self.step = "advance";
        git(repo, &["merge", "--ff-only", &self.sha]).map_err(|e| e.to_string())?;
        if git(repo, &["rev-parse", "HEAD"]).map_err(|e| e.to_string())? != self.sha {
            return Err("checkout HEAD differs from the release".into());
        }
        self.step = "install";
        let mut names = Vec::new();
        install_with(
            repo,
            self.home,
            config.with_keeper_backup,
            plan::plan,
            source.as_ref(),
            |binaries| {
                snapshot
                    .capture_binaries(bin, &binaries)
                    .map_err(io::Error::other)?;
                names = binaries;
                Ok(())
            },
        )
        .map_err(|e| e.to_string())?;
        drop(source);
        self.step = "install-units";
        snapshot.install_units(config, self.home)?;
        self.step = "readback";
        let release = readback(repo, &self.sha, self.home, config.with_keeper_backup)
            .map_err(|e| e.to_string())?;
        self.step = "binary-health";
        binary_health(repo, bin, &names)?;
        self.step = "keeper-whoami";
        health(repo, &config.whoami)?;
        self.step = "dry-run-spawn";
        spawn_health(repo, &config.spawn)?;
        self.step = "failed-units-after";
        let failed = failed_units(repo)?;
        let newly_failed = failed
            .difference(failed_before)
            .cloned()
            .collect::<Vec<_>>();
        if !newly_failed.is_empty() {
            self.step = "newly-failed-units";
            return Err(format!("units newly failed: {}", newly_failed.join(", ")));
        }
        tree(&release)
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
        if snapshot.published(&self.config.repo, |sha| {
            receipt(shared, sha, &self.config.host)
        })? {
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

    /// Fence a release only after a failed health probe.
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
            let bad = shared.join(format!("{}.bad", self.sha));
            match atomic::write(&bad, redact::redact(error).as_bytes()) {
                Ok(()) => fenced = true,
                Err(error) => self.finding("mark-bad", &error.to_string()),
            }
        }
        self.restore(snapshot, error);
        if fenced {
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
        let restored = snapshot.restore(self.config, self.home);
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
    receipt_matches(&receipt_path(shared, sha, host), sha)
}

/// Recover older timer journals using the local rollout policy for the same checkout.
pub(super) fn legacy_receipt(
    repo: &Path,
    home: &Path,
    xdg_config: Option<&Path>,
    sha: &str,
) -> Result<bool, String> {
    let config: Config = serde_json::from_reader(
        File::open(cli::policy_path(home, xdg_config))
            .map_err(|error| format!("cannot read rollout policy for legacy journal: {error}"))?,
    )
    .map_err(|error| format!("cannot parse rollout policy for legacy journal: {error}"))?;
    config.validate()?;
    if config.repo.canonicalize().map_err(|e| e.to_string())?
        != repo.canonicalize().map_err(|e| e.to_string())?
    {
        return Err("rollout policy for legacy journal belongs to a different checkout".into());
    }
    recovery_receipt(&receipt_path(&config.shared_dir(), sha, &config.host), sha)
}

/// Require the receipt store to be accessible before treating a missing receipt as unpublished.
fn recovery_receipt(path: &Path, sha: &str) -> Result<bool, String> {
    if !path.is_absolute() || path.parent().is_none_or(|parent| !parent.is_dir()) {
        return Err("the rollout receipt directory is unavailable".into());
    }
    receipt_matches(path, sha)
}

/// Compare the publication record to the exact revision in the journal or policy.
fn receipt_matches(path: &Path, sha: &str) -> Result<bool, String> {
    match fs::read_to_string(path) {
        Ok(value) => Ok(value == sha),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}
