//! Restart the Keeper once, in a quiet moment, when a release changed the code it runs.
use super::{
    keeper_quiet,
    restart_plan::{restart_unit, Restarter},
    rollout::mirrors,
    running_units::KEEPER,
    units::query,
};
use crate::{deploy_manifest::stamp::sha256_file, land::deploy_host::Sys, land::keeper_schema};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};

const DATABASE_FORM: &str = "src/plangraph/keeper/schema.py";
const PACKAGE: &str = "src/plangraph";
const BACKUP_AGE: Duration = Duration::from_secs(3600);

/// The site's switch: a `restart_keeper` object in `host-sync.json` turns the restart on.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    /// The Keeper item that receives the incident of a failed restart.
    pub(super) incident_key: String,
    #[serde(default = "quiet_wait")]
    pub(super) quiet_wait_secs: u64,
    #[serde(default = "ready_wait")]
    pub(super) ready_wait_secs: u64,
}

fn quiet_wait() -> u64 {
    30
}

fn ready_wait() -> u64 {
    60
}

/// The one restart a release is allowed, written before it is dispatched.
#[derive(Serialize, Deserialize, Default, Clone)]
pub(super) struct Attempt {
    pub(super) head: String,
    /// A mirror advanced for the restart, with the revision to return it to.
    checkout: Option<(PathBuf, String)>,
    pub(super) verified: bool,
    recovered: bool,
    incident: bool,
}

/// The receipt of the latest restart attempt.
pub(super) fn attempt_path(state: &Path) -> PathBuf {
    state.join("keeper-restart.json")
}

/// Read the latest restart attempt of this computer.
pub(super) fn attempt(state: &Path) -> Result<Attempt, String> {
    let path = attempt_path(state);
    match fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Attempt::default()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn save(state: &Path, attempt: &Attempt) -> Result<(), String> {
    let bytes = serde_json::to_vec(attempt).map_err(|error| error.to_string())?;
    fs::create_dir_all(state)
        .and_then(|()| crate::atomic::write(&attempt_path(state), &bytes))
        .map_err(|error| error.to_string())
}

/// What the Keeper step did with one activated release.
pub(super) enum Activation {
    /// The running Keeper already has this release's code.
    Unneeded,
    /// Restarted and read back; writes stay fenced while the file lives.
    Restarted(fs::File),
    /// A write or close pass is running; try again in a later cycle.
    Busy(String),
    /// Nothing was restarted, for the stated reason.
    Blocked(String),
    /// The restart was dispatched and its readback failed.
    Failed(String, fs::File),
}

/// One activated, not yet receipted release and the host around it.
pub(super) struct Release<'a> {
    pub(super) repo: &'a Path,
    pub(super) home: &'a Path,
    /// The host-sync state directory, where the attempt is kept.
    pub(super) state: PathBuf,
    pub(super) base: &'a str,
    pub(super) sha: &'a str,
    pub(super) installed: PathBuf,
    pub(super) mirrors: &'a mirrors::Checkouts,
    pub(super) whoami: &'a [String],
    pub(super) sys: &'a dyn Sys,
    pub(super) proc: &'a Path,
}

#[path = "keeper_readback.rs"]
mod readback;

struct Unit {
    pid: u32,
    restarts: u64,
    invocation: String,
    directory: PathBuf,
}

impl Release<'_> {
    /// The running Keeper service, or `None` when it has no process.
    fn unit(&self) -> Result<Option<Unit>, String> {
        let (shown, text) = query(
            self.sys,
            &[
                "show",
                "--property=MainPID,NRestarts,InvocationID,WorkingDirectory",
                KEEPER,
            ],
        )
        .map_err(|error| error.to_string())?;
        let value = |key: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
                .map(str::trim)
        };
        let pid = value("MainPID").and_then(|pid| pid.parse::<u32>().ok());
        match (shown, pid) {
            (true, Some(0)) => Ok(None),
            (true, Some(pid)) => Ok(Some(Unit {
                pid,
                restarts: value("NRestarts")
                    .and_then(|count| count.parse().ok())
                    .ok_or("the Keeper unit reports no restart count")?,
                invocation: value("InvocationID").unwrap_or_default().into(),
                directory: value("WorkingDirectory")
                    .filter(|path| !path.is_empty())
                    .ok_or("the Keeper unit has no working directory")?
                    .into(),
            })),
            _ => Err(format!("cannot read {KEEPER}")),
        }
    }

    fn git(&self, checkout: &Path, args: &[&str]) -> Result<String, String> {
        super::git(checkout, args).map_err(|error| error.to_string())
    }

    /// The identity of one path at one revision; absent paths compare as equal to each other.
    fn object(&self, revision: &str, path: &str) -> Option<String> {
        self.git(
            self.repo,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{revision}:{path}"),
            ],
        )
        .ok()
    }

    fn executable(&self, pid: u32) -> PathBuf {
        self.proc.join(pid.to_string()).join("exe")
    }

    /// Restart the Keeper if, and only if, every condition for a safe restart holds.
    pub(super) fn activate(
        &self,
        settings: &Settings,
        restarter: &mut dyn Restarter,
    ) -> Activation {
        match self.try_activate(settings, restarter) {
            Ok(activation) => activation,
            Err(reason) => Activation::Blocked(format!("BLOCKED keeper: {reason}")),
        }
    }

    fn try_activate(
        &self,
        settings: &Settings,
        restarter: &mut dyn Restarter,
    ) -> Result<Activation, String> {
        // A stopped Keeper holds no old code: it loads this release when it starts.
        let Some(unit) = self.unit()? else {
            return Ok(Activation::Unneeded);
        };
        let primary = self
            .repo
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let checkout = unit
            .directory
            .canonicalize()
            .map_err(|error| format!("{}: {error}", unit.directory.display()))?;
        let mirrored = checkout != primary;
        let loaded = if mirrored {
            self.git(&checkout, &["rev-parse", "HEAD"])?
        } else {
            self.base.into()
        };
        self.git(
            self.repo,
            &["cat-file", "-e", &format!("{loaded}^{{commit}}")],
        )?;
        let installed = sha256_file(&self.installed)?;
        let binary = sha256_file(&self.executable(unit.pid))? != installed;
        if !binary && self.object(&loaded, PACKAGE) == self.object(self.sha, PACKAGE) {
            return Ok(Activation::Unneeded);
        }
        let blocked = |reason: String| Ok(Activation::Blocked(format!("BLOCKED {reason}")));
        let previous = attempt(&self.state)?;
        if previous.head == self.sha {
            return blocked(format!(
                "attempt: this release already had its one Keeper restart; check the Keeper, then remove {}",
                attempt_path(&self.state).display()
            ));
        }
        if self.object(&loaded, DATABASE_FORM) != self.object(self.sha, DATABASE_FORM) {
            return blocked(format!("schema: the release changes {DATABASE_FORM}"));
        }
        let guard = keeper_quiet::directory(&self.state);
        let Some(marker) = keeper_quiet::marker(&guard).filter(|marker| marker.pid == unit.pid)
        else {
            return blocked(
                "quiet capability: the running Keeper publishes no quiet guard; restart it once by hand"
                    .into(),
            );
        };
        let python = || {
            let mut command = Command::new(if cfg!(windows) { "python" } else { "python3" });
            command.arg("-B");
            command
        };
        let needed = keeper_schema::at(self.repo, self.sha, &python)?;
        if marker.schema != Some(needed) {
            return blocked(format!(
                "schema: the new code needs migration {needed}, the live database reports {}",
                marker
                    .schema
                    .map_or_else(|| "none".into(), |version| version.to_string())
            ));
        }
        let backups = self.home.join(".local/share/plangraph/backups");
        if !recent_backup(&backups) {
            return blocked(format!(
                "backup: no Keeper backup of the last hour in {}",
                backups.display()
            ));
        }
        let mirror = self.mirrors.values().find(|mirror| mirror.is_at(&checkout));
        if mirrored && mirror.is_none() {
            return blocked(format!(
                "checkout: {} is not a registered checkout mirror",
                checkout.display()
            ));
        }
        let wait = Duration::from_secs(settings.quiet_wait_secs);
        let Some(fence) = keeper_quiet::fence(&guard, wait).map_err(|error| error.to_string())?
        else {
            return Ok(Activation::Busy(format!(
                "BLOCKED busy: a write request or merge-close pass still ran after {} s",
                wait.as_secs()
            )));
        };
        let mut record = Attempt {
            head: self.sha.into(),
            checkout: mirrored.then(|| (checkout.clone(), loaded.clone())),
            ..Attempt::default()
        };
        // Durable before the first change: an interrupted cycle must not restart a second time.
        save(&self.state, &record)?;
        if let Some(mirror) = mirror.filter(|_| mirrored) {
            if let Err(error) = mirrors::advance(mirror, self.sha) {
                save(&self.state, &previous)?;
                return Err(error);
            }
        }
        let outcome = restart_unit(unit.pid, &checkout, KEEPER, restarter)
            .and_then(|()| self.wait_ready(settings, &unit));
        Ok(match outcome {
            Ok(()) => {
                record.verified = true;
                match save(&self.state, &record) {
                    Ok(()) => Activation::Restarted(fence),
                    Err(error) => Activation::Failed(error, fence),
                }
            }
            Err(reason) => Activation::Failed(format!("Keeper readback failed: {reason}"), fence),
        })
    }

    /// Return the Keeper to the restored release after its one restart.
    pub(super) fn recover(&self, restarter: &mut dyn Restarter) -> Result<(), String> {
        let mut record = attempt(&self.state)?;
        // Re-activating the running release restores no older code, so there is nothing to undo.
        if record.head != self.sha || record.recovered || self.base == self.sha {
            return Ok(());
        }
        let mirror = record.checkout.as_ref().map_or(Ok(()), |(checkout, head)| {
            self.git(checkout, &["reset", "--keep", head]).map(drop)
        });
        // A crash loop can leave the unit at its start limit, which refuses a restart.
        let _ = query(self.sys, &["reset-failed", KEEPER]);
        let restarted = restart_unit(0, self.repo, KEEPER, restarter);
        record.recovered = mirror.is_ok() && restarted.is_ok();
        record.verified = false;
        save(&self.state, &record)?;
        mirror.and(restarted)
    }

    /// File one incident for this release's attempt, after the quiet fence is released.
    pub(super) fn report(&self, settings: &Settings, reason: &str) -> Result<(), String> {
        let mut record = attempt(&self.state)?;
        if record.head != self.sha || record.incident || record.verified {
            return Ok(());
        }
        record.incident = true;
        save(&self.state, &record)?;
        self.incident(settings, reason)
    }

    /// Record the failure on the configured Keeper item. An unclear reply is never sent again.
    fn incident(&self, settings: &Settings, reason: &str) -> Result<(), String> {
        let client = self
            .whoami
            .iter()
            .position(|word| word == "whoami")
            .ok_or("the health command has no whoami verb")?;
        let text = format!(
            "Host sync restarted the Keeper for release {} and rolled back: {}",
            self.sha,
            pg_worker_core::redact::redact(reason)
        );
        let mut command = Command::new(&self.whoami[0]);
        command
            .args(&self.whoami[1..client])
            .args(["incident", &settings.incident_key, "--text", &text])
            .current_dir(self.repo);
        let output = pg_worker_core::host_command::capture(&mut command, Duration::from_secs(30))
            .map_err(|error| format!("Keeper incident: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "Keeper incident: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    }
}

/// A verified dump written within the last hour.
fn recent_backup(directory: &Path) -> bool {
    fs::read_dir(directory).is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("keeper-schema-seq")
                && name.ends_with(".dump")
                && entry
                    .metadata()
                    .and_then(|metadata| metadata.modified())
                    .is_ok_and(|written| {
                        SystemTime::now()
                            .duration_since(written)
                            .map_or(true, |age| age <= BACKUP_AGE)
                    })
        })
    })
}

#[cfg(all(test, unix))]
#[path = "keeper_activation_tests.rs"]
mod tests;
