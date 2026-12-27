//! Gate and activate the exact landed release on one host.
use super::{
    binary_dir, git, readback, rollout_artifacts::BuildRelease, stamp_path, state_path, InstallHost,
};
use super::{controller, units};
use crate::{atomic, ci_watch::github::Gh, oversight};
use pg_worker_core::redact;
use std::{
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
pub(super) use health_checks::UnitBaseline;
use health_checks::{binary_health, health_within, retry, spawn_health, wait_for, KEEPER_START};
#[path = "rollout_cli.rs"]
mod cli;
#[path = "rollout_markers.rs"]
mod markers;
#[path = "rollout_preflight.rs"]
mod preflight;
#[path = "rollout_preview.rs"]
mod preview;
#[path = "rollout_acceptance.rs"]
mod release_acceptance;
#[path = "rollout_revert.rs"]
mod revert;
#[path = "rollout_unit_evidence.rs"]
mod unit_evidence;
#[path = "rollout_unit_owner.rs"]
pub(super) mod unit_owner;
#[path = "rollout_unit_retry.rs"]
mod unit_retry;
pub(in crate::host_sync) use cli::run;
pub(crate) use cli::run_acceptance;
pub(super) use markers::observed_activation;
pub(crate) use release_acceptance::{acceptance_receipt, AcceptanceReceipt};

/// Follow the executing deployment, with the default policy as a fallback for older journals.
#[cfg(target_os = "linux")]
pub(super) fn keeper_renewal_pending(home: &Path) -> Result<bool, String> {
    let configured = cli::configured_rollout(home)
        .ok()
        .and_then(|config| config.keeper_renewal);
    crate::keeper_deploy::pending_on_host(&state_path(home), configured.as_deref())
}

#[path = "rollout_config.rs"]
mod config;
pub(super) use config::check_mirrors;
use config::Config;

/// Leave provider liveness failures to the scheduled probe and Oversight.
fn default_non_release_health_units() -> Vec<String> {
    vec!["plangraph-review-probe.service".into()]
}

impl Config {
    /// Locate the repository namespace after verifying the shared store is available.
    fn shared(&self) -> Result<PathBuf, String> {
        if !self.shared_state.is_dir() {
            return Err("the configured shared_state directory is unavailable".into());
        }
        Ok(self.shared_dir())
    }
}

struct Cycle<'a> {
    config: &'a Config,
    home: &'a Path,
    sha: String,
    step: &'static str,
    dry_run: bool,
    unit_health: unit_evidence::UnitHealth,
}

const UNIT_FAILURE_STEP: &str = "newly-failed-units";
const UNIT_FAILURE_PREFIX: &str = "units newly failed: ";
const RECEIPTED_BASE_PREFIX: &str = "last receipted release: ";

impl Cycle<'_> {
    /// Advance mirrors and check freshness after publishing the healthy activation receipt.
    fn finish_cycle(&mut self, receipt: &serde_json::Value) -> Result<Option<String>, String> {
        self.step = "freshness";
        if self.dry_run {
            self.preview_finish();
            return Ok(None);
        }
        mirrors::sync(self)?;
        let reader_current = receipt["process_reader_current"] == true;
        if let Err(error) = oversight::release_recovered(
            self.home,
            &self.config.host,
            reader_current,
            &self.sha,
            &self.unit_health.recovered,
        ) {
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
        carryover: &std::collections::BTreeMap<String, String>,
    ) -> Result<serde_json::Value, String> {
        let config = self.config;
        let repo = &config.repo;
        let (names, failed_before) = super::rollout_handoff::publish_release(
            repo,
            &self.sha,
            &InstallHost::local(self.home, &config.host),
            config.with_keeper_backup,
            source.as_ref(),
            &config.units,
            snapshot,
            |stage| self.step = stage,
            || UnitBaseline::capture(repo, carryover).map_err(io::Error::other),
        )
        .map_err(|e| e.to_string())?;
        drop(source);
        self.step = "readback";
        let release = readback(
            repo,
            &self.sha,
            self.home,
            config.with_keeper_backup,
            super::Readback::Full,
        )
        .map_err(|e| e.to_string())?;
        self.activation_health(bin, &names, &release, failed_before)?;
        Ok(release)
    }

    /// Check the same release health after activation by either installed CLI version.
    fn activation_health(
        &mut self,
        bin: &Path,
        names: &[String],
        release: &serde_json::Value,
        failed_before: UnitBaseline,
    ) -> Result<(), String> {
        let config = self.config;
        let repo = &config.repo;
        self.step = "binary-health";
        binary_health(repo, bin, names)?;
        self.step = "controller-path";
        let whoami = controller::pinned(repo, bin, &config.whoami)?;
        let spawn = controller::pinned(repo, bin, &config.spawn)?;
        self.step = "keeper-whoami";
        let started = std::time::Instant::now();
        wait_for(
            self.step,
            KEEPER_START,
            || started.elapsed(),
            std::thread::sleep,
            |budget| health_within(repo, &whoami, budget),
        )?;
        self.step = "dry-run-spawn";
        retry(self.step, || spawn_health(repo, &spawn))?;
        self.step = "failed-units-after";
        let newly_failed = failed_before.newly_failed(repo, |unit| {
            config
                .non_release_health_units
                .iter()
                .any(|entry| entry == unit)
                || units::withheld(release, unit)
        })?;
        self.observe_reruns(&newly_failed);
        if !self.unit_health.failures.is_empty() {
            self.step = UNIT_FAILURE_STEP;
            let failures: Vec<_> = self
                .unit_health
                .failures
                .keys()
                .map(String::as_str)
                .collect();
            return Err(format!("{UNIT_FAILURE_PREFIX}{}", failures.join(", ")));
        }
        Ok(())
    }

    /// Resolve a pending journal before evaluating another release.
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
            recovery_receipt(&receipt_path(shared, sha, &self.config.host), sha)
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
        let error = "previous rollout has no verifiable receipt";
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
        prior_good: Option<&str>,
        candidate: Option<&super::rollout_handoff::Candidate>,
    ) {
        let mut fenced = false;
        if let Some(base) = prior_good.filter(|_| {
            matches!(
                self.step,
                "binary-health" | "keeper-whoami" | "dry-run-spawn" | UNIT_FAILURE_STEP
            )
        }) {
            let reason = format!("{}: {error}", self.step);
            let unit_base = (self.step == UNIT_FAILURE_STEP).then_some(base);
            match markers::record_failure(shared, &self.sha, &reason, unit_base) {
                Ok((bad, generation)) => {
                    fenced = bad;
                    if let Some(generation) = generation {
                        if let Err(error) = self.remember_unit_failure(base, generation) {
                            eprintln!("WARN host-sync unit evidence: {error}");
                        }
                    }
                }
                Err(error) => self.finding("record-health-failure", &error),
            }
        }
        self.restore(snapshot, error);
        if fenced {
            if let Err(error) = markers::clear_pending(shared, &self.sha) {
                self.finding("clear-pending", &error);
            }
            self.request_revert(shared, gh, candidate);
        }
    }

    /// Reconcile the revert against the landing that owns the recorded failure.
    fn request_revert(
        &self,
        shared: &Path,
        gh: &mut Gh,
        candidate: Option<&super::rollout_handoff::Candidate>,
    ) {
        let result = fs::read_to_string(shared.join(format!("{}.bad", self.sha)))
            .map_err(|error| error.to_string())
            .and_then(|reason| {
                unit_owner::resolve(self, shared, &reason, candidate)
                    .map_err(|error| format!("revert withheld: {error}"))
            })
            .and_then(|owner| {
                let requested = shared.join(format!("{owner}.revert-requested"));
                revert::request_once(gh, &owner, &requested)
            });
        if let Err(error) = result {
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
            inbox_missed(step, &error);
        }
    }
}

/// A busy inbox is logged as a wait; the bounded write is not replayed.
fn inbox_missed(step: &str, error: &str) {
    if step == "configuration" && error.ends_with("contention deadline expired") {
        eprintln!("WAIT host-sync inbox: busy ({error})");
    } else {
        eprintln!("FAIL host-sync inbox: {error}");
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

/// Use an applicable local policy to verify publication of a journal without a recorded origin.
pub(super) fn legacy_receipt(
    repo: &Path,
    home: &Path,
    xdg_config: Option<&Path>,
    sha: &str,
) -> bool {
    let Ok(config) = File::open(cli::policy_path(home, xdg_config))
        .and_then(|file| serde_json::from_reader::<_, Config>(file).map_err(io::Error::other))
    else {
        return false;
    };
    let Ok(repo) = repo.canonicalize() else {
        return false;
    };
    config.validate().is_ok()
        && config.repo.canonicalize().is_ok_and(|path| path == repo)
        && recovery_receipt(&receipt_path(&config.shared_dir(), sha, &config.host), sha)
}

/// Confirm publication when the shared receipt is readable and matches the journal's revision.
fn recovery_receipt(path: &Path, sha: &str) -> bool {
    path.is_absolute() && receipt_matches(path, sha).unwrap_or(false)
}

/// Compare the publication record to the exact revision in the journal or policy.
fn receipt_matches(path: &Path, sha: &str) -> Result<bool, String> {
    match fs::read_to_string(path) {
        Ok(value) => Ok(value == sha),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}
