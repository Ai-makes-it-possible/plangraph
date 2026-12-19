//! Gate a candidate revision and choose its activation source.
use super::super::{
    object_id,
    refresh_main::{fetch_main, verify_current},
    ReleaseStamp,
};
use super::health_checks::{command, failed_units};
use super::{
    atomic, binary_dir, defer, git, markers, preview, readback, receipt, receipt_path, restore,
    state_path, Cycle, Gh,
};
use crate::{land::keeper_schema, oversight::release_gate};
use std::{
    collections::BTreeSet, ffi::OsStr, fs, io, path::Path, process::Command, time::SystemTime,
};

impl Cycle<'_> {
    /// Serialize changes to the host and shared release state for the whole cycle.
    pub(super) fn run(&mut self) -> Result<Option<String>, String> {
        self.config.validate()?;
        let config = self.config;
        let repo = &config.repo;
        let state = state_path(self.home);
        self.step = "lock";
        let (local_available, _local) = self.lock(&state, "host-rollout")?;
        if !local_available {
            return defer("another local rollout is running");
        }
        let mut gh = Gh {
            repo: config.github_repo.clone(),
        };
        self.step = "shared-state";
        let shared = config.shared()?;
        let (fleet_available, _fleet) = self.lock(&shared, "rollout")?;
        if !fleet_available {
            return defer("another fleet rollout is running");
        }

        self.step = "checkout";
        if git(repo, &["symbolic-ref", "--quiet", "HEAD"]).map_err(|e| e.to_string())?
            != "refs/heads/main"
        {
            return Err("host checkout must be on main".into());
        }
        self.trace("OK checkout", format!("{} is on main", repo.display()));
        let pending = state.join("rollout-restore.json");
        self.recover(&pending, &shared)?;
        self.step = "fetch";
        self.sha = if self.dry_run {
            preview::remote_tip(repo)?
        } else {
            fetch_main(repo).map_err(|e| e.to_string())?
        };
        if !object_id(&self.sha) {
            return Err("origin/main has no full revision".into());
        }
        self.trace("OK fetch precheck", format!("origin main = {}", self.sha));
        self.trace(
            "PLAN fetch",
            format!("update origin/main in {}", repo.display()),
        );
        self.step = "checkout-freshness";
        verify_clean(repo)?;
        let base = git(repo, &["rev-parse", "HEAD"]).map_err(|e| e.to_string())?;
        let prefix = shared.join(&self.sha);
        self.step = "bad-release";
        match fs::read_to_string(prefix.with_extension("bad")) {
            Ok(reason) if reason == markers::SCHEMA_HOLD => {
                return Err("fleet has held this Keeper schema change".into());
            }
            Ok(_) => {
                if self.dry_run {
                    self.trace(
                        "PLAN revert",
                        format!(
                            "reconcile request in {} for {}",
                            config.github_repo, self.sha
                        ),
                    );
                } else {
                    self.request_revert(&shared, &mut gh);
                }
                return Err("fleet has marked this release bad".into());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        if prefix
            .with_extension("held")
            .try_exists()
            .map_err(|e| e.to_string())?
        {
            return Err("fleet has held this Keeper schema change".into());
        }
        self.trace(
            "OK bad-release",
            format!("{} has no bad or held marker", prefix.display()),
        );
        self.step = "checks";
        if !release_gate(&mut gh, &self.sha)? {
            return defer("required checks are pending");
        }
        self.trace(
            "OK checks",
            format!(
                "{} required checks green on {}",
                config.github_repo, self.sha
            ),
        );
        self.step = "canary";
        if config.host != config.canary && !receipt(&shared, &self.sha, &config.canary)? {
            return defer(&format!(
                "waiting for the canary receipt from {}",
                config.canary
            ));
        }
        self.trace(
            "OK canary",
            if config.host == config.canary {
                format!("{} is the canary", config.host)
            } else {
                format!(
                    "verified {}",
                    receipt_path(&shared, &self.sha, &config.canary).display()
                )
            },
        );
        self.step = "checkout-freshness";
        self.trace("OK checkout", format!("checkout clean at {base}"));
        if self.dry_run
            && git(
                repo,
                &["cat-file", "-e", &format!("{}^{{commit}}", self.sha)],
            )
            .is_err()
        {
            return Err(format!("{} is unavailable locally; the live fetch is required before ancestry and schema can be checked", self.sha));
        }
        git(repo, &["merge-base", "--is-ancestor", &base, &self.sha])
            .map_err(|_| "origin/main is not a fast-forward of the host checkout")?;
        self.trace(
            "OK checkout",
            format!("{base} can fast-forward to {}", self.sha),
        );
        self.step = "schema";
        let python = || {
            let mut command = Command::new(if cfg!(windows) { "python" } else { "python3" });
            command.arg("-B");
            command
        };
        let before = keeper_schema::at(repo, &base, &python)?;
        let after = keeper_schema::at(repo, &self.sha, &python)?;
        if before != after {
            let held = prefix.with_extension("held");
            if self.dry_run {
                self.trace("PLAN hold", held.display());
            } else {
                atomic::write(&held, markers::SCHEMA_HOLD.as_bytes()).map_err(|e| e.to_string())?;
            }
            return Err(format!(
                "held release with Keeper schema change {before} to {after}"
            ));
        }
        self.trace(
            "OK schema",
            format!("Keeper schema version {after} unchanged"),
        );
        let bin = binary_dir(self.home);
        let local_receipt = receipt_path(&shared, &self.sha, &config.host);
        self.step = "host-receipts";
        let prior_good = has_good_receipt(&shared, &config.host)?;
        self.trace(
            "OK host-receipts",
            format!("{} prior good receipt = {prior_good}", config.host),
        );
        if base == self.sha && receipt(&shared, &self.sha, &config.host)? {
            self.step = "readback";
            match readback(
                repo,
                &self.sha,
                self.home,
                config.with_keeper_backup,
                !self.dry_run,
            )
            .map_err(|error| error.to_string())
            {
                Ok(release) => {
                    let tree = release["rust_tree"].as_str().unwrap_or_default();
                    self.trace("OK readback", format!("verified local release {tree}"));
                    return self.finish_cycle(&release);
                }
                Err(error) => self.trace(
                    "PLAN invalidate-receipt",
                    format!(
                        "{}: {}",
                        local_receipt.display(),
                        super::redact::redact(&error)
                    ),
                ),
            }
            if !self.dry_run {
                fs::remove_file(&local_receipt).map_err(|error| error.to_string())?;
            }
        }

        self.step = "build-host-release";
        let source = config
            .build_host
            .as_ref()
            .map(|host| host.release(repo, &self.sha, config.with_keeper_backup))
            .transpose()
            .map_err(|error| error.to_string())?
            .flatten();
        if self.dry_run {
            self.step = "failed-units-before";
            let failed = failed_units(repo)?;
            self.trace(
                "OK failed-units-before",
                format!("systemctl --user list-units --state=failed: {failed:?}"),
            );
            self.step = "install-precheck";
            let release =
                ReleaseStamp::from_revision(repo, &self.sha).map_err(|error| error.to_string())?;
            self.trace(
                "OK release-inputs",
                format!("Rust tree {} at {}", release.rust_tree, release.head),
            );
            self.preview_install(
                &base,
                &pending,
                &bin,
                source.as_ref(),
                &local_receipt,
                prior_good,
            )?;
            return Ok(None);
        }
        self.step = "snapshot";
        let mut snapshot = restore::Snapshot::start(&pending, config, self.home, &base, &self.sha)?;
        let release = self
            .activate(&mut snapshot, &bin, source)
            .inspect_err(|error| {
                self.fail_install(&snapshot, &shared, &mut gh, error, prior_good)
            })?;
        self.step = "publish-receipt";
        // Clear the failed health cycle before the receipt commits this activation.
        let publish = markers::clear_pending(&shared, &self.sha)
            .map_err(|error| format!("clear pending health failure: {error}"))
            .and_then(|()| {
                atomic::write(&local_receipt, self.sha.as_bytes())
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = publish {
            self.fail_install(&snapshot, &shared, &mut gh, &error, prior_good);
            return Err(error);
        }
        snapshot.finish()?;
        self.finish_cycle(&release)
    }
}

/// Check that a checkout has no staged, unstaged, or unignored local changes.
fn verify_clean(repo: &Path) -> Result<(), String> {
    if let Some(path) = crate::deploy_manifest::stamp::hidden_index_path(repo, &[])
        .map_err(|error| error.to_string())?
    {
        return Err(format!(
            "host checkout has hidden Git index flags on {path}"
        ));
    }
    let status = git(
        repo,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain",
            "--untracked-files=normal",
        ],
    )
    .map_err(|error| error.to_string())?;
    if status.is_empty() {
        return Ok(());
    }
    Err("host checkout has local changes".into())
}

/// Require the checked-out source to match the fetched origin tip before installation.
pub(super) fn verify_activation_checkout(repo: &Path, expected: &str) -> Result<(), String> {
    verify_current(repo, expected).map_err(|error| error.to_string())?;
    verify_clean(repo)
}

pub(super) struct UnitBaseline {
    failed: BTreeSet<String>,
    cutoff: String,
}

impl UnitBaseline {
    /// Capture failed units and the journal cutoff just before publication.
    pub(super) fn capture(repo: &Path) -> Result<Self, String> {
        let failed = failed_units(repo)?;
        let time = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|error| error.to_string())?;
        let cutoff = format!("--until=@{}.{:06}", time.as_secs(), time.subsec_micros());
        Ok(Self { failed, cutoff })
    }

    /// Confirm apparent new failures against results recorded before the install.
    pub(super) fn newly_failed(
        &self,
        repo: &Path,
        excluded: &[String],
    ) -> Result<Vec<String>, String> {
        let failed = failed_units(repo)?;
        let mut newly_failed = Vec::new();
        for unit in failed.difference(&self.failed) {
            if !excluded.contains(unit) && !last_result_failed(repo, unit, &self.cutoff)? {
                newly_failed.push(unit.clone());
            }
        }
        Ok(newly_failed)
    }
}

/// Read the latest completion from the user manager, even if the unit started again.
fn last_result_failed(repo: &Path, unit: &str, cutoff: &str) -> Result<bool, String> {
    const UNIT_FAILED: &str = "be02cf6855d2428ba40df7e9d022f03d";
    const UNIT_SUCCEEDED: &str = "7ad2d189f7e94e70a38c781354912448";
    const UNIT_STARTED: &str = "39f53479d3a045ac8e11786248231fbf";
    let result = command(
        repo,
        OsStr::new("journalctl"),
        &[
            "--user",
            "--quiet",
            "--no-pager",
            "--lines=1",
            "--output=json",
            "--output-fields=MESSAGE_ID",
            cutoff,
            "_COMM=systemd",
            &format!("USER_UNIT={unit}"),
            &format!("MESSAGE_ID={UNIT_FAILED}"),
            &format!("MESSAGE_ID={UNIT_SUCCEEDED}"),
            &format!("MESSAGE_ID={UNIT_STARTED}"),
        ],
    )?;
    if result.trim().is_empty() {
        return Ok(false);
    }
    let entry: serde_json::Value = serde_json::from_str(&result)
        .map_err(|error| format!("invalid completion record for {unit}: {error}"))?;
    Ok(entry["MESSAGE_ID"] == UNIT_FAILED)
}

/// Look for a valid receipt from this host, including revisions other than the candidate.
fn has_good_receipt(shared: &Path, host: &str) -> Result<bool, String> {
    let entries = match fs::read_dir(shared) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.to_string()),
    };
    let suffix = format!(".{host}.good");
    for entry in entries {
        let name = entry.map_err(|error| error.to_string())?.file_name();
        let Some(sha) = name
            .to_str()
            .and_then(|name| name.strip_suffix(&suffix))
            .filter(|sha| object_id(sha))
        else {
            continue;
        };
        if receipt(shared, sha, host)? {
            return Ok(true);
        }
    }
    Ok(false)
}
