//! Run activation and health checks from the exact release just installed.
use super::{binary_dir, health_checks, readback, restore::Snapshot, state_path, units, Config};
use crate::host_sync::{release::executable, Env};
use pg_worker_core::{host_command, redact::redact};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::{self, Read, Seek, Write},
    path::Path,
    process::Command,
    time::Duration,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request<C> {
    sha: String,
    config: C,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nonce: Option<[u8; 32]>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Step {
    CandidateActivation,
    InstallUnits,
    Readback,
    BinaryHealth,
    KeeperWhoami,
    DryRunSpawn,
}

impl Step {
    /// Keep the established finding labels across the candidate process boundary.
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::CandidateActivation => "candidate-activation",
            Self::InstallUnits => "install-units",
            Self::Readback => "readback",
            Self::BinaryHealth => "binary-health",
            Self::KeeperWhoami => "keeper-whoami",
            Self::DryRunSpawn => "dry-run-spawn",
        }
    }

    /// Attach the originating step to a sanitized failure.
    fn failure(self, error: impl std::fmt::Display) -> Failure {
        Failure {
            step: self,
            error: redact(&error.to_string()),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Failure {
    pub(super) step: Step,
    pub(super) error: String,
}

/// Dispatch the activation protocol to the candidate's installed CLI.
pub(super) fn activate(
    config: &Config,
    home: &Path,
    sha: &str,
    names: &[String],
    snapshot: &mut Snapshot,
) -> Result<Value, Failure> {
    let program = executable("plangraph");
    if !names.contains(&program) {
        // Older custom manifests can install a tool set without the main CLI.
        return apply(config, home, sha, snapshot);
    }
    let activation_error = |error: &dyn std::fmt::Display| Step::CandidateActivation.failure(error);
    let mut nonce = [0; 32];
    getrandom::fill(&mut nonce).map_err(|error| activation_error(&error))?;
    let bytes = serde_json::to_vec(&Request {
        config,
        sha: sha.into(),
        nonce: Some(nonce),
    })
    .map_err(|error| activation_error(&error))?;
    let mut request =
        tempfile::tempfile().map_err(|error| Step::CandidateActivation.failure(error))?;
    request
        .write_all(&bytes)
        .map_err(|error| activation_error(&error))?;
    snapshot
        .authorize(&bytes)
        .map_err(|error| activation_error(&error))?;
    request
        .rewind()
        .map_err(|error| Step::CandidateActivation.failure(error))?;
    let response = host_command::capture_with_environment(
        Command::new(binary_dir(home).join(program))
            .args(["host-sync", "--activate-candidate"])
            .current_dir(&config.repo)
            .stdin(request),
        Duration::from_secs(360),
    )
    .map_err(|error| Step::CandidateActivation.failure(error))?;
    if !response.stderr.is_empty() {
        eprint!("{}", redact(&String::from_utf8_lossy(&response.stderr)));
    }
    if !response.status.success() {
        return Err(
            Step::CandidateActivation.failure(format!("candidate exited {}", response.status))
        );
    }
    let reply: Result<Value, Failure> =
        serde_json::from_slice(&response.stdout).map_err(|error| {
            Step::CandidateActivation.failure(format!("invalid candidate response: {error}"))
        })?;
    reply.and_then(|receipt| {
        if receipt["head"] != sha || receipt["status"] != "current" {
            return Err(Step::CandidateActivation
                .failure("candidate receipt differs from the selected revision"));
        }
        Ok(receipt)
    })
}

/// Check the pinned release and run activation operations under the supervisor's journal.
fn apply(
    config: &Config,
    home: &Path,
    sha: &str,
    snapshot: &mut Snapshot,
) -> Result<Value, Failure> {
    let repo = &config.repo;
    if !snapshot.matches_release(repo, sha) {
        return Err(Step::CandidateActivation.failure("candidate has no matching rollout journal"));
    }
    config
        .validate()
        .map_err(|error| Step::CandidateActivation.failure(error))?;
    let receipt = readback(repo, sha, home, config.with_keeper_backup, true)
        .map_err(|error| Step::Readback.failure(error))?;
    units::activate(repo, home, sha, &config.units, snapshot)
        .map_err(|error| Step::InstallUnits.failure(error))?;
    let names: Vec<_> = receipt["binaries"]
        .as_object()
        .into_iter()
        .flat_map(|bins| bins.keys().cloned())
        .collect();
    health_checks::binary_health(repo, &binary_dir(home), &names)
        .map_err(|error| Step::BinaryHealth.failure(error))?;
    health_checks::retry(Step::KeeperWhoami.label(), || {
        health_checks::keeper_health(repo, &config.whoami, config.keeper_principal.as_deref())
    })
    .map_err(|error| Step::KeeperWhoami.failure(error))?;
    health_checks::retry(Step::DryRunSpawn.label(), || {
        health_checks::spawn_health(repo, &config.spawn)
    })
    .map_err(|error| Step::DryRunSpawn.failure(error))?;
    if !snapshot.legacy() {
        for timer in units::plan(repo, sha, &config.units)
            .map_err(|error| Step::InstallUnits.failure(error))?
            .timers_to_enable
        {
            snapshot
                .enable_timer(&timer)
                .map_err(|error| Step::InstallUnits.failure(error))?;
        }
    }
    Ok(receipt)
}

/// Receive one private activation request and return a machine-readable outcome.
pub(super) fn run() -> i32 {
    let result = (|| {
        let home = Env::from_process().home.ok_or_else(|| {
            Step::CandidateActivation.failure("HOME is required for candidate activation")
        })?;
        let state = state_path(&home);
        let err = |reason: &str| Step::CandidateActivation.failure(reason);
        let _request_lock = super::cycle_lock(&state.join("candidate-request"))
            .map_err(|error| err(&error))?
            .ok_or_else(|| err("another candidate activation is running"))?;
        if crate::atomic::lock_available(&state.join("host-rollout"))
            .map_err(|error| Step::CandidateActivation.failure(error))?
        {
            return Err(err(
                "candidate activation requires a live rollout supervisor",
            ));
        }
        let mut bytes = Vec::new();
        io::stdin()
            .lock()
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| Step::CandidateActivation.failure(error))?;
        if bytes.len() > 1024 * 1024 {
            return Err(err("candidate activation request is too large"));
        }
        let mut snapshot = Snapshot::load(&state.join("rollout-restore.json"))
            .map_err(|error| err(&error))?
            .ok_or_else(|| err("candidate has no matching rollout journal"))?;
        let request: Request<Config> = serde_json::from_slice(&bytes)
            .map_err(|_| err("invalid candidate activation request"))?;
        match request.nonce {
            Some(_) => snapshot.consume(&bytes).map_err(|error| err(&error))?,
            #[cfg(target_os = "linux")]
            None => {
                if !snapshot.matches_release(&request.config.repo, &request.sha) {
                    return Err(err("candidate has no matching rollout journal"));
                }
                snapshot
                    .consume_legacy(&binary_dir(&home).join(executable("plangraph")))
                    .map_err(|error| err(&error))?;
            }
            #[cfg(not(target_os = "linux"))]
            None => {
                return Err(err(
                    "candidate activation request is not authorized by the supervisor",
                ))
            }
        }
        apply(&request.config, &home, &request.sha, &mut snapshot)
    })();
    match serde_json::to_writer(io::stdout().lock(), &result) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}
