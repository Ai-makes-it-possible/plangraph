//! Versioned subprocess boundary for candidate-owned activation and verification.
use super::super::rollout::{restore::Snapshot, unit_owner, UnitBaseline};
use super::super::{
    claude_hooks, executable, readback, state_path, unit_plan, verify_installed, BuildRelease,
    InstallHost, Readback, ReleaseReceipt, ReleaseStamp,
};
use crate::deploy_manifest::stamp::{sha256_bytes, sha256_file};
use crate::host_sync::host_profile;
use pg_worker_core::run::record_io::atomic_write_private;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
const SCHEMA: u8 = 1;
use super::ARG;

#[path = "rollout_step.rs"]
mod bounded;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    schema: u8,
    repo: PathBuf,
    home: PathBuf,
    head: String,
    release_digest: String,
    executable_digest: String,
    keeper: bool,
    operation: Operation,
}

#[derive(Deserialize, Serialize)]
pub(super) enum Operation {
    Plan {
        staged: PathBuf,
        units: Vec<String>,
    },
    Activate {
        staged: PathBuf,
        units: Vec<String>,
        snapshot: PathBuf,
        base: String,
        host: String,
        carryover: Option<BTreeMap<String, String>>,
        profile: bool,
    },
    Verify(Readback),
    Owner {
        marker: String,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    schema: u8,
    request: String,
    head: String,
    payload: Value,
}

impl Request {
    /// Form a versioned request using only committed and content-addressed release inputs.
    pub(super) fn new(
        repo: &Path,
        home: &Path,
        release: &ReleaseStamp,
        keeper: bool,
        executable_digest: &str,
        operation: Operation,
    ) -> io::Result<Self> {
        if !home.is_absolute() {
            return Err(io::Error::other(
                "candidate release requires an absolute home",
            ));
        }
        Ok(Self {
            schema: SCHEMA,
            repo: repo.canonicalize()?,
            home: home.to_owned(),
            head: release.head.clone(),
            release_digest: release.digest.clone(),
            executable_digest: executable_digest.into(),
            keeper,
            operation,
        })
    }
}

/// Invoke verified bytes within the operation's time budget.
pub(super) fn invoke(executable: &Path, request: Request) -> io::Result<Value> {
    let (step, limit) = match request.operation {
        Operation::Plan { .. } => ("candidate planning", 120),
        Operation::Activate { .. } => ("candidate activation", 540),
        Operation::Verify(_) => ("candidate readback", 120),
        Operation::Owner { .. } => ("candidate owner lookup", 120),
    };
    invoke_step(executable, request, step, Duration::from_secs(limit))
}

/// Require a reply for this exact request before accepting success.
fn invoke_step(
    executable: &Path,
    request: Request,
    step: &str,
    limit: Duration,
) -> io::Result<Value> {
    if sha256_file(executable).map_err(io::Error::other)? != request.executable_digest {
        return Err(io::Error::other(
            "candidate executable differs from the verified artifact",
        ));
    }
    let scratch = tempfile::tempdir()?;
    let input = scratch.path().join("request.json");
    let output = scratch.path().join("reply.json");
    let bytes = serde_json::to_vec(&request)?;
    atomic_write_private(&input, &bytes)?;
    let result = bounded::capture(
        step,
        Command::new(executable)
            .args(["host-sync", ARG])
            .arg(&input)
            .arg(&output)
            .current_dir(&request.repo)
            .stdin(Stdio::null()),
        limit,
    )?;
    if !result.status.success() {
        return Err(io::Error::other(format!(
            "candidate release v1 refused: {}",
            pg_worker_core::redact::redact(String::from_utf8_lossy(&result.stderr).trim())
        )));
    }
    let reply: Reply = serde_json::from_slice(&fs::read(output)?)?;
    if reply.schema != SCHEMA || reply.head != request.head || reply.request != sha256_bytes(&bytes)
    {
        return Err(io::Error::other(
            "candidate reply does not bind the requested operation",
        ));
    }
    io::stdout().write_all(&result.stdout)?;
    io::stderr().write_all(&result.stderr)?;
    Ok(reply.payload)
}

#[derive(Serialize, Deserialize)]
pub(in crate::host_sync::release) struct Activation {
    pub(in crate::host_sync::release) receipt: Value,
    pub(in crate::host_sync::release) binaries: Vec<String>,
    pub(in crate::host_sync::release) baseline: Option<UnitBaseline>,
}

/// Dispatch the private protocol in the selected candidate, with no recursive handoff.
pub(in crate::host_sync) fn run(args: &[OsString]) -> i32 {
    let result = match args {
        [input, output] => respond(Path::new(input), Path::new(output)),
        _ => Err(io::Error::other("invalid candidate release request")),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("candidate release: {error}");
            1
        }
    }
}

/// Verify the request envelope and compute the selected operation using this CLI's strict decoder.
fn respond(input: &Path, output: &Path) -> io::Result<()> {
    let bytes = fs::read(input)?;
    let request: Request = serde_json::from_slice(&bytes)?;
    let release = ReleaseStamp::from_revision(&request.repo, &request.head)?;
    if request.schema != SCHEMA
        || !request.home.is_absolute()
        || request.head != release.head
        || request.release_digest != release.digest
        || sha256_file(&env::current_exe()?).map_err(io::Error::other)? != request.executable_digest
    {
        return Err(io::Error::other(
            "candidate request release, protocol or executable mismatch",
        ));
    }
    let payload = match &request.operation {
        Operation::Plan { staged, units } => {
            let source = staged_source(staged, &release, &request.executable_digest)?;
            plan_candidate(&request, units, &source.receipt)?;
            json!({"planned": true})
        }
        Operation::Activate {
            staged,
            units,
            snapshot,
            base,
            host,
            carryover,
            profile,
        } => {
            let state = state_path(&request.home);
            if snapshot.canonicalize()? != state.join("rollout-restore.json").canonicalize()?
                || crate::atomic::lock_available(&state.join("host-rollout"))?
            {
                return Err(io::Error::other(
                    "candidate activation requires the active host rollout lock",
                ));
            }
            let source = staged_source(staged, &release, &request.executable_digest)?;
            let mut snapshot = Snapshot::load(snapshot)
                .map_err(io::Error::other)?
                .ok_or_else(|| {
                    io::Error::other("candidate activation requires the restore journal")
                })?;
            snapshot.verify_candidate(&request.repo, base, &request.head)?;
            plan_candidate(&request, units, &source.receipt)?;
            let observed = activate(
                &request,
                &mut snapshot,
                &source,
                units,
                host,
                carryover.as_ref(),
                *profile,
            )?;
            serde_json::to_value(observed)?
        }
        Operation::Verify(scope) => readback::readback_local(
            &request.repo,
            &request.head,
            &request.home,
            request.keeper,
            *scope,
        )?,
        Operation::Owner { marker } => {
            json!(
                unit_owner::revert_revision(&request.repo, &request.head, marker)
                    .map_err(io::Error::other)?
            )
        }
    };
    let reply = Reply {
        schema: SCHEMA,
        request: sha256_bytes(&bytes),
        head: release.head,
        payload,
    };
    atomic_write_private(output, &serde_json::to_vec(&reply)?)
}

#[cfg(test)]
#[test]
/// A candidate running in the checkout cannot reinterpret a relative HOME.
fn candidate_request_rejects_relative_home() {
    let repo = tempfile::tempdir().unwrap();
    let release = ReleaseStamp {
        head: "fixture-head".into(),
        rust_tree: "fixture-tree".into(),
        manifest_sha256: "fixture-manifest".into(),
        deploy_tree: "fixture-deploy".into(),
        digest: "fixture-release".into(),
    };
    let result = Request::new(
        repo.path(),
        Path::new("relative-home"),
        &release,
        false,
        "fixture-executable",
        Operation::Verify(Readback::Full),
    );
    assert!(matches!(result, Err(error) if error.to_string().contains("absolute home")));
}

#[cfg(all(test, target_os = "linux"))]
#[test]
/// The error of a step that ran out of time says which step, what it ran and how long it had.
fn a_timed_out_step_names_the_step_the_command_and_the_limit() {
    let repo = tempfile::tempdir().unwrap();
    let candidate = repo.path().join("candidate");
    pg_worker_core::executable_test_support::write_executable(
        &candidate,
        "#!/bin/sh\nsleep 30\n:\n",
    );
    let release = ReleaseStamp {
        head: "fixture-head".into(),
        rust_tree: "fixture-tree".into(),
        manifest_sha256: "fixture-manifest".into(),
        digest: "fixture-release".into(),
        deploy_tree: "fixture-deploy".into(),
    };
    let request = Request::new(
        repo.path(),
        repo.path(),
        &release,
        false,
        &sha256_file(&candidate).unwrap(),
        Operation::Verify(Readback::Full),
    )
    .unwrap();
    let error = invoke_step(
        &candidate,
        request,
        "candidate activation",
        Duration::from_secs(3),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut, "{error}");
    assert_eq!(
        error.to_string(),
        "candidate activation timed out after 3s; last child command: `sleep 30`"
    );
}

/// Bind the staged set and candidate executable to the same independently verified stamp.
fn staged_source<'a>(
    path: &'a Path,
    release: &ReleaseStamp,
    executable_digest: &str,
) -> io::Result<BuildRelease<'a>> {
    let receipt = ReleaseReceipt::load(&path.join("release"), release)?;
    if receipt.activated_head() != release.head
        || receipt
            .binaries
            .get(&executable("plangraph"))
            .is_none_or(|artifact| artifact.sha256 != executable_digest)
    {
        return Err(io::Error::other(
            "staged candidate is not bound to the release",
        ));
    }
    verify_installed(path, &receipt)?;
    Ok(BuildRelease::staged(path, receipt))
}

/// Strictly verify staged hook programs and unit inputs before mutation starts.
fn plan_candidate(
    request: &Request,
    explicit: &[String],
    receipt: &ReleaseReceipt,
) -> io::Result<()> {
    let (repo, head, home) = (&request.repo, &request.head, &request.home);
    // An older launcher leaves the backup out unless its policy asks for it. A keeper host takes
    // no such release: its backup unit would run a missing or old program.
    if !request.keeper && super::super::keeper_backup(home, None).map_err(io::Error::other)? {
        return Err(io::Error::other(
            "keeper_backup_required: this release was staged without pg-keeper-backup and this \
             host holds the keeper role; set \"with_keeper_backup\": true in host-sync.json, or \
             pass --with-keeper-backup, until the installed program selects it by role",
        ));
    }
    claude_hooks::require_covered(repo, head, home, request.keeper, receipt)?;
    unit_plan::preflight(&request.repo, &request.head, &request.home, explicit)
}

/// Use the same release publisher, journal and readback as ordinary activation.
fn activate(
    request: &Request,
    snapshot: &mut Snapshot,
    source: &BuildRelease<'_>,
    explicit: &[String],
    host: &str,
    carryover: Option<&BTreeMap<String, String>>,
    profile: bool,
) -> io::Result<Activation> {
    let repo = &request.repo;
    let home = &request.home;
    let (binaries, baseline) = super::publish_release(
        repo,
        &request.head,
        &InstallHost::local(home, host),
        request.keeper,
        Some(source),
        explicit,
        snapshot,
        |_| {},
        || {
            carryover
                .map(|carryover| UnitBaseline::capture(repo, carryover).map_err(io::Error::other))
                .transpose()
        },
    )?;
    if profile {
        host_profile::observe_local_release(repo, home, |paths| {
            snapshot.capture_profile(paths).map_err(io::Error::other)
        })?;
    }
    let receipt =
        readback::readback_local(repo, &request.head, home, request.keeper, Readback::Full)?;
    println!("RELEASE HANDOFF v1 {}", request.head);
    Ok(Activation {
        receipt,
        binaries,
        baseline,
    })
}
