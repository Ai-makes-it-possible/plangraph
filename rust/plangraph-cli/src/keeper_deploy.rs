//! Switch a Keeper drop-in, prove the running deployment, and restore it on failure.
use crate::{atomic, land::keeper_schema};
use pg_worker_core::host_command;
use serde::Deserialize;
use serde_json::Value;
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};

#[cfg(unix)]
mod migration;
mod native;
mod probes;
mod registry;
#[cfg(unix)]
pub use migration::verify_migration_startup;
mod startup;

pub(crate) const KEEPER: &str = "plangraph-keeper.service";
const STEP_LIMIT: Duration = Duration::from_secs(30);
// Full snapshots contain item descriptions and evidence as well as claim state.
const SNAPSHOT_STDOUT_LIMIT: usize = 64 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Deploy {
    previous_checkout: PathBuf,
    checkout: PathBuf,
    drop_in: PathBuf,
    candidate_drop_in: PathBuf,
    spawner_service: String,
    client: PathBuf,
    claim_role: String,
    probe_item: String,
    close_role: String,
    close_item: String,
    decision: String,
    decisions_repo: Option<PathBuf>,
    decisions_path: PathBuf,
}

impl Deploy {
    /// Require exact file locations and a relative origin decisions document.
    fn validate(&self) -> Result<(), String> {
        if [
            &self.previous_checkout,
            &self.checkout,
            &self.drop_in,
            &self.candidate_drop_in,
            &self.client,
        ]
        .iter()
        .any(|path| !path.is_absolute())
            || self
                .decisions_repo
                .as_ref()
                .is_some_and(|path| !path.is_absolute())
            || self.decisions_path.as_os_str().is_empty()
            || !self
                .decisions_path
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err("invalid Keeper deployment paths".into());
        }
        let plain = |word: &str| {
            !word.is_empty()
                && !word.starts_with('-')
                && word
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        };
        if !self.spawner_service.ends_with(".service")
            || self.spawner_service == KEEPER
            || [
                &self.spawner_service,
                &self.claim_role,
                &self.probe_item,
                &self.close_role,
                &self.close_item,
                &self.decision,
            ]
            .iter()
            .any(|word| !plain(word))
            || self.probe_item == self.close_item
        {
            return Err("invalid Keeper deployment probe or unit".into());
        }
        Ok(())
    }

    /// Return the verified invocation and keep the previous drop-in until smoke passes.
    fn run(&self, landed: Option<&str>) -> Result<String, String> {
        self.validate()?;
        let revision = crate::land::git::out(&self.checkout, &["rev-parse", "HEAD"])?;
        if landed.is_some_and(|landed| landed != revision) {
            return Err(
                "Keeper deployment checkout differs from the authorized landed revision".into(),
            );
        }
        let _lock = atomic::try_lock(&self.drop_in).map_err(|error| error.to_string())?;
        let saved = self.drop_in.with_extension("before-deploy");
        #[cfg(target_os = "linux")]
        let _host_lock = std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| lock_host_journal(&crate::host_sync::release::state_path(&home), &saved))
            .transpose()?;
        let native = native::Native::new(self);
        if saved.try_exists().map_err(|error| error.to_string())? {
            self.restore(&saved, &native, native.recorded()?.as_ref(), true)?;
            return Err(
                "restored a Keeper deployment interrupted before smoke confirmation".into(),
            );
        }
        let python = || crate::base_fresh::python_command(None);
        if keeper_schema::at(&self.previous_checkout, "HEAD", &python)?
            != keeper_schema::at(&self.checkout, &revision, &python)?
        {
            return Err("Keeper schema changed; use the protected migration restart".into());
        }
        let registry = registry::render(&self.checkout, &revision, landed.is_some())?;
        self.require_idle(&self.previous_checkout)?;
        let previous_program = native.save()?;
        let candidate_digest = if previous_program.is_some() {
            Some(native.candidate()?)
        } else {
            self.require_tree(&self.previous_checkout)?;
            None
        };
        atomic::copy(&self.drop_in, &saved).map_err(|error| error.to_string())?;
        let mut restart_attempted = false;
        let result: Result<_, String> = (|| {
            self.publish_drop_in(registry.as_deref())?;
            if previous_program.is_some() {
                native.clear_override()?;
                ctl(&["daemon-reload"], "reload Keeper drop-in")?;
                native.require_candidate_launcher()?;
            } else {
                self.reload_checkout(&self.checkout)?;
            }
            self.require_idle(&self.previous_checkout)?;
            let previous = startup::invocation(STEP_LIMIT)?;
            if let Some(program) = &previous_program {
                program.verify()?;
                if candidate_digest.as_deref() != Some(native.candidate()?.as_str()) {
                    return Err("installed Keeper program changed before restart".into());
                }
            }
            restart_attempted = true;
            restart_keeper()?;
            let started = startup::invocation(STEP_LIMIT)?
                .filter(|id| previous.as_ref() != Some(id))
                .ok_or("keeper_native_refresh_missing: restart reported no new invocation")?;
            self.restart_spawner()?;
            self.smoke(Instant::now() + Duration::from_secs(60))?;
            startup::verify(&started, Instant::now() + STEP_LIMIT)?;
            if let Some(digest) = &candidate_digest {
                native::verify(digest)?;
            }
            Ok(started)
        })();
        match result {
            Ok(invocation) => {
                fs::remove_file(saved).map_err(|error| error.to_string())?;
                native.complete(true)?;
                eprintln!("KEEPER DEPLOY SMOKE ok");
                Ok(invocation)
            }
            Err(reason) => match self.restore(
                &saved,
                &native,
                previous_program.as_ref(),
                restart_attempted,
            ) {
                Ok(()) => Err(format!(
                    "{reason}; restored previous Keeper checkout and drop-in"
                )),
                Err(error) => Err(format!("{reason}; Keeper rollback failed: {error}")),
            },
        }
    }

    /// Publish the candidate and its manifest-managed environment in one file replacement.
    fn publish_drop_in(&self, registry: Option<&str>) -> Result<(), String> {
        let publish = || {
            let Some(registry) = registry else {
                return atomic::copy(&self.candidate_drop_in, &self.drop_in);
            };
            atomic::regular(&self.candidate_drop_in)?;
            let mut body = fs::read(&self.candidate_drop_in)?;
            body.extend_from_slice(registry.as_bytes());
            atomic::write_keeping_permissions(&self.drop_in, &body)
        };
        publish().map_err(|error| format!("publish Keeper drop-in: {error}"))
    }

    /// Restore the previous configuration even if the candidate cannot serve requests.
    fn restore(
        &self,
        saved: &Path,
        native: &native::Native,
        program: Option<&native::Previous>,
        restart_attempted: bool,
    ) -> Result<(), String> {
        atomic::copy(saved, &self.drop_in).map_err(|error| error.to_string())?;
        if let Some(program) = program {
            native.restore(program)?;
            ctl(&["daemon-reload"], "reload Keeper drop-in")?;
            native.require_rollback_launcher()?;
        } else {
            self.reload_checkout(&self.previous_checkout)?;
        }
        if restart_attempted {
            restart_keeper()?;
            if let Some(program) = program {
                program.verify_rollback()?;
            }
            self.restart_spawner()?;
        }
        fs::remove_file(saved).map_err(|error| error.to_string())?;
        native.complete(false)
    }

    /// Reload the drop-in and verify which checkout the next start would use.
    fn reload_checkout(&self, checkout: &Path) -> Result<(), String> {
        ctl(&["daemon-reload"], "reload Keeper drop-in")?;
        self.require_tree(checkout)
    }

    /// Restart the spawner after switching Keeper.
    fn restart_spawner(&self) -> Result<(), String> {
        ctl(&["restart", &self.spawner_service], "restart spawner")
    }

    /// Read the effective service directory from the user manager.
    fn require_tree(&self, checkout: &Path) -> Result<(), String> {
        let directory = checked(
            Command::new("systemctl").args([
                "--user",
                "show",
                "-p",
                "WorkingDirectory",
                "--value",
                KEEPER,
            ]),
            STEP_LIMIT,
            "read Keeper working directory",
        )?;
        let expected = checkout.canonicalize().map_err(|error| error.to_string())?;
        if Path::new(directory.trim()).canonicalize().ok().as_ref() != Some(&expected) {
            return Err("Keeper unit does not name the expected deployment checkout".into());
        }
        Ok(())
    }
}

/// Restart the Keeper user service after publishing or restoring its drop-in.
fn restart_keeper() -> Result<(), String> {
    ctl(&["restart", KEEPER], "restart Keeper")
}

/// Run a bounded systemd user-manager operation.
fn ctl(args: &[&str], step: &str) -> Result<(), String> {
    checked(
        Command::new("systemctl").arg("--user").args(args),
        STEP_LIMIT,
        step,
    )
    .map(|_| ())
}

/// Keep service or client output private while retaining the failed operation and exit status.
fn checked(command: &mut Command, limit: Duration, step: &str) -> Result<String, String> {
    if limit.is_zero() {
        return Err(format!("{step}: smoke deadline expired"));
    }
    let output = checked_output(host_command::capture(command, limit), step)?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Capture a successful bounded operation without emitting its output.
fn checked_output(output: io::Result<Output>, step: &str) -> Result<Output, String> {
    let output = output.map_err(|error| format!("{step}: {error}"))?;
    if !output.status.success() {
        return Err(format!("{step}: {}", output.status));
    }
    Ok(output)
}

/// Load and execute a configured same-schema deployment.
pub fn run(config: &Path) -> Result<(), String> {
    load(config)?.run(None).map(|_| ())
}

/// Deploy the authorized Keeper checkout and return the invocation that passed smoke.
pub(crate) fn run_landed(config: &Path, revision: &str) -> Result<String, String> {
    load(config)?.run(Some(revision))
}

/// A checked deployment remains pending until its smoke or rollback commits.
#[cfg(target_os = "linux")]
pub(crate) fn pending(config: &Path) -> Result<bool, String> {
    load(config)?
        .drop_in
        .with_extension("before-deploy")
        .try_exists()
        .map_err(|error| error.to_string())
}

#[cfg(target_os = "linux")]
const HOST_JOURNAL: &str = "keeper-deploy-journal.json";

/// Let independent readbacks follow the actual deployment journal, even after interruption.
#[cfg(target_os = "linux")]
pub(crate) fn pending_on_host(state: &Path, default_config: Option<&Path>) -> Result<bool, String> {
    if let Some(journal) = host_journal(state)? {
        if journal.try_exists().map_err(|error| error.to_string())? {
            return Ok(true);
        }
    }
    Ok(default_config.map(pending).transpose()?.unwrap_or(false))
}

/// Serialize deployments across config files and preserve an unfinished journal on this host.
#[cfg(target_os = "linux")]
fn lock_host_journal(state: &Path, journal: &Path) -> Result<fs::File, String> {
    fs::create_dir_all(state).map_err(|error| error.to_string())?;
    let path = state.join(HOST_JOURNAL);
    let lock = atomic::try_lock(&path).map_err(|error| error.to_string())?;
    if let Some(previous) = host_journal(state)? {
        if previous != journal && previous.try_exists().map_err(|error| error.to_string())? {
            return Err("a different Keeper deployment still awaits smoke or rollback".into());
        }
    }
    let bytes = serde_json::to_vec(journal).map_err(|error| error.to_string())?;
    atomic::write(&path, &bytes).map_err(|error| error.to_string())?;
    Ok(lock)
}

/// Read the journal path recorded before the selected Keeper drop-in can change.
#[cfg(target_os = "linux")]
fn host_journal(state: &Path) -> Result<Option<PathBuf>, String> {
    let path = state.join(HOST_JOURNAL);
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| error.to_string()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// A deployment chosen outside the default policy stays pending across separate readbacks.
#[cfg(target_os = "linux")]
#[test]
fn keeper_deploy_pending_follows_the_selected_config_journal() {
    let state = tempfile::tempdir().unwrap();
    let journal = state.path().join("explicit.before-deploy");
    let lock = lock_host_journal(state.path(), &journal).unwrap();
    fs::write(&journal, "previous drop-in").unwrap();
    assert!(pending_on_host(state.path(), None).unwrap());
    drop(lock);
    assert!(pending_on_host(state.path(), None).unwrap());
    let other = state.path().join("other.before-deploy");
    assert!(lock_host_journal(state.path(), &other).is_err());
    fs::remove_file(journal).unwrap();
    assert!(!pending_on_host(state.path(), None).unwrap());
}

/// Read deployment inputs before contacting the user manager.
fn load(config: &Path) -> Result<Deploy, String> {
    let file = fs::File::open(config)
        .map_err(|error| format!("Keeper deployment configuration: {error}"))?;
    serde_json::from_reader(file).map_err(|error| error.to_string())
}
