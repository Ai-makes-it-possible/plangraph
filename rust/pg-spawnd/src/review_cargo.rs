use crate::launch::LaunchSpec;
use pg_worker_core::run::supervise::FinishHook;
use std::{collections::BTreeMap, path::Path};

#[cfg(unix)]
use std::{fs, io, path::PathBuf, process::Command};

#[cfg(unix)]
const SCRATCH_PREFIX: &str = "plangraph-claude-review-";
#[cfg(unix)]
const TARGET: &str = "CARGO_TARGET_DIR";

/// A launch reply and any private Cargo target it owns before supervision.
pub(crate) struct PreparedLaunch {
    pub spec: LaunchSpec,
    pub cargo_target: Option<PendingTarget>,
}

impl From<LaunchSpec> for PreparedLaunch {
    /// Ordinary launch replies have no private Cargo target to transfer.
    fn from(spec: LaunchSpec) -> Self {
        Self {
            spec,
            cargo_target: None,
        }
    }
}

/// Reclaim a prepared target if its launch is discarded before supervision.
pub(crate) struct PendingTarget {
    #[cfg(unix)]
    owned: Option<OwnedTarget>,
}

impl Drop for PendingTarget {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(owned) = &self.owned {
            if !matches!(owned.reclaim(None), Ok(true)) {
                eprintln!("review Cargo target reclaim skipped after discarded launch");
            }
        }
    }
}

#[cfg(unix)]
#[derive(Clone)]
struct OwnedTarget {
    state: PathBuf,
    boundary: PathBuf,
    target: PathBuf,
    original: fs::Metadata,
}

#[cfg(unix)]
impl OwnedTarget {
    /// Capture the verified directory identity before handing the attempt to the supervisor.
    fn from_env(state: &Path, run_id: &str, env: &BTreeMap<String, String>) -> Option<Self> {
        let (boundary, target, original) = private_target(state, run_id, env)?;
        Some(Self {
            state: state.into(),
            boundary,
            target,
            original,
        })
    }

    /// Run the same boundary and lease checks for discarded and finished attempts.
    fn reclaim(&self, repo: Option<&Path>) -> io::Result<bool> {
        pg_worker_core::cargo_cache::reclaim_finished_review_target_for(
            &self.boundary,
            &self.target,
            &self.original,
            repo,
            Some(&self.state),
        )
    }
}

/// Reserve an isolated target and pass it through the adapter's existing placement protocol.
#[cfg(unix)]
pub(crate) fn prepare(
    state: &Path,
    run_id: &str,
    command: &mut Command,
) -> io::Result<tempfile::TempDir> {
    use pg_worker_core::cargo_build_target;

    let (scratch, pin) = reserve(state, run_id)?;
    command
        .env_remove(cargo_build_target::BUILD_MOUNTS)
        .envs(cargo_build_target::pinned_environment(&pin)?);
    Ok(scratch)
}

/// Reserve and track the private target directly for a native harness.
#[cfg(unix)]
pub(crate) fn prepare_native(
    state: &Path,
    run_id: &str,
    spec: LaunchSpec,
    dry_run: bool,
) -> io::Result<PreparedLaunch> {
    let (scratch, pin) = reserve(state, run_id)?;
    let mut launch = PreparedLaunch::from(spec);
    launch.spec.env.extend(
        pg_worker_core::cargo_build_target::pinned_environment(&pin)?
            .map(|(key, value)| (key.into(), value)),
    );
    launch.cargo_target = handoff(state, run_id, scratch, &mut launch.spec.env, dry_run)?;
    Ok(launch)
}

/// Create an isolated target inside the run-owned launch boundary.
#[cfg(unix)]
fn reserve(
    state: &Path,
    run_id: &str,
) -> io::Result<(
    tempfile::TempDir,
    pg_worker_core::cargo_build_target::Placement,
)> {
    use pg_worker_core::{cargo_build_target::Placement, run::record_io};

    if !pg_worker_core::run::record::valid_run_id(run_id) {
        return Err(io::Error::other("invalid review run ID"));
    }
    record_io::ensure_private_dir(state)?;
    let mut boundary = state.canonicalize()?;
    for component in ["launch", run_id] {
        boundary.push(component);
        match record_io::create_private_dir(&boundary) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            result => result?,
        }
        if !boundary.symlink_metadata()?.is_dir() || boundary.canonicalize()? != boundary {
            return Err(io::Error::other(
                "review Cargo launch directory is redirected",
            ));
        }
    }
    let scratch = tempfile::Builder::new()
        .prefix(SCRATCH_PREFIX)
        .tempdir_in(boundary)?;
    let target = scratch.path().join("cargo-target");
    record_io::create_private_dir(&target)?;
    Ok((scratch, Placement::legacy(target)))
}

/// Track the rendered target until supervision begins, dropping unused and dry-run targets.
#[cfg(unix)]
pub(crate) fn handoff(
    state: &Path,
    run_id: &str,
    scratch: tempfile::TempDir,
    env: &mut BTreeMap<String, String>,
    dry_run: bool,
) -> io::Result<Option<PendingTarget>> {
    env.remove(pg_worker_core::cargo_build_target::PIN_ENV);
    if !env.contains_key(TARGET) {
        return Ok(None);
    }
    let owned = OwnedTarget::from_env(state, run_id, env).ok_or_else(|| {
        io::Error::other("review Cargo target is outside launch scratch or unavailable")
    })?;
    let reserved = owned.target == scratch.path().join("cargo-target");
    if dry_run {
        if !reserved && !owned.reclaim(None)? {
            return Err(io::Error::other(
                "dry-run review Cargo target could not be reclaimed",
            ));
        }
        return Ok(None);
    }
    if reserved {
        // From here the pending guard, rather than TempDir, owns checked removal.
        let _ = scratch.keep();
    }
    Ok(Some(PendingTarget { owned: Some(owned) }))
}

/// Reclaim only the adapter-owned Cargo target, leaving launch inputs and shared caches intact.
pub(crate) fn finishing(
    state: &Path,
    run_id: &str,
    env: &BTreeMap<String, String>,
    pending: Option<PendingTarget>,
    hook: FinishHook,
) -> FinishHook {
    #[cfg(unix)]
    if let Some(owned) = pending
        .as_ref()
        .and_then(|target| target.owned.clone())
        .or_else(|| OwnedTarget::from_env(state, run_id, env))
    {
        let cleanup = move |record: &mut pg_worker_core::run::record::RunRecord, survivors| {
            let reason = if survivors {
                Some("survivors")
            } else {
                let repo = record
                    .get("repo")
                    .and_then(serde_json::Value::as_str)
                    .map(Path::new);
                match owned.reclaim(repo) {
                    Ok(true) => None,
                    Ok(false) => Some("leased_or_changed"),
                    Err(_) => Some("guard_or_removal_failed"),
                }
            };
            if let Some(reason) = reason {
                let _ = record.push_event(serde_json::json!({
                    "event": "review_cargo_cleanup_skipped",
                    "reason": reason,
                }));
            }
            reason.is_none()
        };
        let finish_cleanup = cleanup.clone();
        return hook
            .before_terminal(move |record| {
                // A dropped RunSpec still reclaims on start failure. Once the monitor reaches
                // terminal processing it owns cleanup, including groups with surviving children.
                if let Some(mut target) = pending {
                    target.owned = None;
                }
                let survivors = record
                    .get("survivors")
                    .is_some_and(|value| !value.is_null());
                finish_cleanup(record, survivors);
            })
            .with_survivor_cleanup(move |record| {
                if cleanup(record, false) {
                    let _ = record.push_event(serde_json::json!({
                        "event": "review_cargo_reclaimed_after_survivors",
                    }));
                }
            });
    }
    #[cfg(not(unix))]
    let _ = (state, run_id, env, pending);
    hook
}

#[cfg(unix)]
fn private_target(
    state: &Path,
    run_id: &str,
    env: &BTreeMap<String, String>,
) -> Option<(PathBuf, PathBuf, fs::Metadata)> {
    if !pg_worker_core::run::record::valid_run_id(run_id) {
        return None;
    }
    let boundary = state.canonicalize().ok()?.join("launch").join(run_id);
    let target = Path::new(env.get(TARGET)?);
    let scratch = target.parent()?;
    if scratch.parent()? != boundary
        || !scratch.file_name()?.to_str()?.starts_with(SCRATCH_PREFIX)
        || target != scratch.join("cargo-target")
        || target.canonicalize().ok()? != target
    {
        return None;
    }
    let owned = target.symlink_metadata().ok()?;
    owned
        .is_dir()
        .then(|| (boundary, target.to_path_buf(), owned))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;

    /// A launcher-owned target can be reclaimed without Claude-specific environment keys.
    #[test]
    fn reclaims_a_private_target_from_any_review_harness() {
        let state = tempfile::tempdir().unwrap();
        let state = state.path().canonicalize().unwrap();
        let run_id = "run-fixture";
        let target = state.join("launch/run-fixture/plangraph-claude-review-fixture/cargo-target");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("artifact"), "fixture").unwrap();
        let env = BTreeMap::from([("CARGO_TARGET_DIR".into(), target.display().to_string())]);
        let (boundary, target, original) = private_target(&state, run_id, &env).unwrap();
        assert!(
            pg_worker_core::cargo_cache::reclaim_finished_review_target_for(
                &boundary,
                &target,
                &original,
                None,
                Some(&state),
            )
            .unwrap()
        );
        assert!(!target.exists());
    }

    /// A native review owns its private target until the launch is discarded.
    #[test]
    fn native_review_target_lifetime_matches_legacy_adapter_handoff() {
        let state = tempfile::tempdir().unwrap();
        for dry_run in [false, true] {
            let spec = LaunchSpec {
                argv: vec![],
                cwd: state.path().into(),
                env: BTreeMap::from([(TARGET.into(), "/legacy-target".into())]),
                stdin: None,
                prompt: None,
                warnings: None,
                events: None,
                max_request_tokens: None,
                split_inline_diff: false,
            };
            let launch = prepare_native(state.path(), "run-fixture", spec, dry_run).unwrap();
            let target = std::path::PathBuf::from(&launch.spec.env[TARGET]);
            assert_eq!(
                launch.spec.env[TARGET],
                launch.spec.env["CARGO_BUILD_BUILD_DIR"]
            );
            assert!(target.starts_with(state.path().canonicalize().unwrap()));
            assert_eq!(target.exists(), !dry_run);
            drop(launch);
            assert!(!target.exists());
        }
    }

    /// A relative, external, or redirected target never belongs to this review.
    #[test]
    fn rejects_targets_outside_the_review_boundary() {
        let state = tempfile::tempdir().unwrap();
        let root = state.path().canonicalize().unwrap();
        let external = root.join("external/cargo-target");
        fs::create_dir_all(&external).unwrap();
        let scratch = root.join("launch/run-fixture/plangraph-claude-review-fixture");
        fs::create_dir_all(&scratch).unwrap();
        let redirected = scratch.join("cargo-target");
        std::os::unix::fs::symlink(&external, &redirected).unwrap();
        for target in [
            Path::new("cargo-target"),
            external.as_path(),
            redirected.as_path(),
        ] {
            let env = BTreeMap::from([("CARGO_TARGET_DIR".into(), target.display().to_string())]);
            assert!(private_target(&root, "run-fixture", &env).is_none());
        }
        assert!(external.is_dir());
    }
}
