//! A built train's part order, passed to the installed Git pre-push hook.
use super::git;
use super::train::Manifest;
use pg_worker_core::lockfile;
use pg_worker_core::run::record_io::atomic_write_private;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const TRAIN_PREFIX: &str = "land/train-";

pub(super) fn is_train_branch(branch: &str) -> bool {
    branch
        .strip_prefix(TRAIN_PREFIX)
        .is_some_and(|name| !name.is_empty())
}

pub(super) fn manifest_path(repo: &Path, branch: &str) -> Result<PathBuf, String> {
    if !is_train_branch(branch) {
        return Err("train push requires a land/train-* branch".into());
    }
    git::out(repo, &["check-ref-format", &format!("refs/heads/{branch}")])?;
    Ok(manifest_dir(repo)?.join(format!("{branch}.heads")))
}

/// Locate train-order files in the shared Git directory.
pub(super) fn manifest_dir(repo: &Path) -> Result<PathBuf, String> {
    let common = git::out(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    Ok(PathBuf::from(common).join("plangraph/train-manifests"))
}

pub(super) fn write_manifest(repo: &Path, branch: &str, manifest: &Manifest) -> Result<(), String> {
    write_order(repo, branch, manifest, false)
}

/// Save the order of a fresh combined train without overwriting somebody else's manifest.
pub(super) fn write_new_manifest(
    repo: &Path,
    branch: &str,
    manifest: &Manifest,
) -> Result<(), String> {
    write_order(repo, branch, manifest, true)
}

/// Persist the part head order that the shared push check consumes.
fn write_order(repo: &Path, branch: &str, manifest: &Manifest, new: bool) -> Result<(), String> {
    let path = manifest_path(repo, branch)?;
    let mut heads = String::new();
    for part in &manifest.parts {
        heads.push_str(part.merge_head());
        heads.push('\n');
    }
    let create = || -> std::io::Result<()> {
        let dir = path
            .parent()
            .ok_or_else(|| std::io::Error::other("manifest has no parent"))?;
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(heads.as_bytes())?;
        file.persist_noclobber(&path)?;
        Ok(())
    };
    let save_error = |e| format!("cannot save push manifest for {branch}: {e}");
    if new {
        // A frozen delivery receipt is idempotent. Save it before reserving the new order file.
        super::delivery::record(repo, manifest)?;
        return create().map_err(save_error);
    }
    atomic_write_private(&path, heads.as_bytes()).map_err(save_error)?;
    super::delivery::record(repo, manifest)
}

/// Push a built train while excluding other local jobs for its destination branch.
pub(super) fn run(repo: &Path, branch: &str) -> Result<(), String> {
    run_at(repo, branch, None)
}

/// Publish the branch's exact head, optionally bound to a caller's verified candidate.
pub(super) fn run_at(repo: &Path, branch: &str, expected: Option<&str>) -> Result<(), String> {
    let manifest = manifest_path(repo, branch)?;
    if !manifest.is_file() {
        return Err(format!(
            "train push manifest missing for {branch}; build the train first"
        ));
    }
    let started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("read train push start time: {error}"))?
        .as_secs();
    run_job(&manifest, &unit_name(), started, || {
        push_with_manifest(repo, branch, &manifest, expected)
    })
}

/// Use the systemd unit of the running job when available, or its process ID.
fn unit_name() -> String {
    if let Ok(cgroups) = fs::read_to_string("/proc/self/cgroup") {
        if let Some(unit) = cgroups
            .lines()
            .filter_map(|line| line.rsplit('/').next())
            .find(|name| name.ends_with(".service") || name.ends_with(".scope"))
        {
            return unit.to_owned();
        }
    }
    format!("pid-{}", std::process::id())
}

/// Publish the holder before a competing caller can observe the job lock.
fn run_job(
    manifest: &Path,
    unit: &str,
    started: u64,
    push: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let result = manifest.with_extension("push-result");
    let admission = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(manifest.with_extension("push-admission"))
        .map_err(|error| format!("open train push admission: {error}"))?;
    admission
        .lock()
        .map_err(|error| format!("lock train push admission: {error}"))?;
    let Some(_job) = lockfile::try_lock(&manifest.with_extension("push-lock"))
        .map_err(|error| format!("lock train push job: {error}"))?
    else {
        let live = fs::read_to_string(&result)
            .map_err(|error| format!("read live train push holder: {error}"))?;
        let holder = live
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("START "))
            .ok_or("invalid live train push holder")?;
        return Err(format!("REFUSED push_in_flight {holder}"));
    };
    let mut record = format!("START {unit} {started}\n");
    atomic_write_private(&result, record.as_bytes())
        .map_err(|error| format!("record train push start: {error}"))?;
    admission
        .unlock()
        .map_err(|error| format!("unlock train push admission: {error}"))?;

    let outcome = push();
    let status = if outcome.is_ok() { "ok" } else { "failed" };
    record.push_str(&format!("END {status}\n"));
    // An observer that sees END can enter admission after the job lock is released.
    let publish_end = admission
        .lock()
        .and_then(|()| atomic_write_private(&result, record.as_bytes()));
    if let Err(error) = publish_end {
        let detail = format!("record train push end: {error}");
        return Err(match outcome {
            Ok(()) => detail,
            Err(failure) => format!("{failure}\n{detail}"),
        });
    }
    outcome
}

/// Run the existing receipt gate and Git push while the job holds the branch lock.
fn push_with_manifest(
    repo: &Path,
    branch: &str,
    manifest: &Path,
    expected: Option<&str>,
) -> Result<(), String> {
    pg_worker_core::writer_hooks::require(repo, &pg_worker_core::writer_hooks::host_registry())?;
    let reference = format!("refs/heads/{branch}");
    let head = git::out(repo, &["rev-parse", "--verify", &reference])?;
    if let Some(expected) = expected {
        super::tick_forge::check_expected_head(branch, expected, &head)?;
    }
    let policy_paths = [
        "tools/ci_select.py",
        pg_worker_core::check_role::CI_POLICY_SOURCE,
    ];
    let pinned_policy = git::out(
        repo,
        &[
            "ls-tree",
            "-r",
            "--name-only",
            &head,
            "--",
            policy_paths[0],
            policy_paths[1],
        ],
    )?;
    if !pinned_policy.is_empty()
        || policy_paths.into_iter().any(|path| {
            repo.join(path).is_file()
                || git::out(repo, &["cat-file", "-t", &format!("origin/main:{path}")]).is_ok()
        })
    {
        pg_worker_core::fast_check_stamp::landing_gate::require_green(repo, &head)?;
    }
    let local_env = git::out(repo, &["rev-parse", "--local-env-vars"])?;
    // Keep credentials and hook configuration, but keep the push in the chosen checkout.
    let mut command = Command::new("git");
    command.current_dir(repo);
    for variable in local_env.lines() {
        command.env_remove(variable);
    }
    let status = command
        .env("PLANGRAPH_TRAIN_MANIFEST", manifest)
        .env("PREFLIGHT_FAST", "1")
        .args([
            "push",
            "--no-follow-tags",
            "origin",
            &format!("{head}:{reference}"),
        ])
        .status()
        .map_err(|e| format!("train push failed: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("train push failed: {status}"))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::build::{build, publish};
    use super::super::build_tests::{g, part, Fx};
    use super::super::cli;

    /// A branch's own selector requires an exact-head gate receipt even from an older checkout.
    #[test]
    fn review_regression_train_push_reads_the_pinned_tree() {
        let fx = Fx::new();
        let base = fx.base();
        std::fs::create_dir_all(fx.path().join("tools")).unwrap();
        let head = fx.commit(&base, "tools/ci_select.py", "fixture\n");
        let branch = "land/train-fixture";
        g(fx.path(), &["branch", branch, &head]);
        g(fx.path(), &["checkout", "-q", "main"]);
        let manifest = super::manifest_path(fx.path(), branch).unwrap();
        std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        std::fs::write(manifest, "fixture\n").unwrap();
        let error = super::run(fx.path(), branch).unwrap_err();
        assert!(
            error.contains("requires a green lane gate receipt"),
            "{error}"
        );
    }

    /// Delivery failure leaves a fresh train's manifest available for retry.
    #[test]
    fn review_regression_failed_delivery_allows_manifest_retry() {
        let fx = Fx::new();
        let head = fx.commit(&fx.base(), "part.txt", "part\n");
        let manifest = build(&fx.input(vec![part(1, &head, None)], "", None))
            .unwrap()
            .manifest
            .unwrap();
        let branch = "land/train-fixture";
        let block = fx.path().join(".git/plangraph/train-parts");
        std::fs::create_dir_all(block.parent().unwrap()).unwrap();
        std::fs::write(&block, "blocking receipt directory").unwrap();
        assert!(super::write_new_manifest(fx.path(), branch, &manifest).is_err());
        std::fs::remove_file(&block).unwrap();
        super::write_new_manifest(fx.path(), branch, &manifest).unwrap();
        assert!(super::manifest_path(fx.path(), branch).unwrap().is_file());
    }

    #[test]
    fn live_push_refuses_same_branch_and_finishes_its_result_on_exit() {
        let state = tempfile::tempdir().unwrap();
        let manifest = state.path().join("train.heads");
        let other = state.path().join("other.heads");
        let result = manifest.with_extension("push-result");

        let outcome = super::run_job(&manifest, "train-unit", 123, || {
            let duplicate = super::run_job(&manifest, "retry-unit", 124, || {
                panic!("duplicate push started")
            });
            assert_eq!(
                duplicate.unwrap_err(),
                "REFUSED push_in_flight train-unit 123"
            );
            assert_eq!(
                std::fs::read_to_string(&result).unwrap(),
                "START train-unit 123\n"
            );
            super::run_job(&other, "other-unit", 124, || Ok(())).unwrap();
            Err("gate failed".into())
        });
        assert_eq!(outcome.unwrap_err(), "gate failed");
        assert_eq!(
            std::fs::read_to_string(&result).unwrap(),
            "START train-unit 123\nEND failed\n"
        );
        super::run_job(&manifest, "retry-unit", 125, || Ok(())).unwrap();
        assert_eq!(
            std::fs::read_to_string(result).unwrap(),
            "START retry-unit 125\nEND ok\n"
        );
    }

    #[test]
    fn train_push_uses_the_built_manifest_and_runs_the_hook() {
        let fx = Fx::new();
        let base = fx.base();
        let head = fx.commit(&base, "part.txt", "part\n");
        let manifest = build(&fx.input(vec![part(1, &head, None)], "", None))
            .unwrap()
            .manifest
            .unwrap();
        let branch = "land/train-fixture";
        publish(fx.path(), branch, &manifest).unwrap();

        let remote = tempfile::tempdir().unwrap();
        g(remote.path(), &["init", "-q", "--bare"]);
        g(
            fx.path(),
            &["remote", "add", "origin", remote.path().to_str().unwrap()],
        );

        let hook = fx.path().join(".git/hooks/pre-push");
        let script = format!(
            "#!/bin/sh\n\
             test \"$PREFLIGHT_FAST\" = 1 || exit 1\n\
             test \"$(cat \"$PLANGRAPH_TRAIN_MANIFEST\")\" = {head} || exit 1\n\
             touch .git/hook-ran\n"
        );
        pg_worker_core::executable_test_support::write_private_executable(&hook, script);
        let args = [
            "push",
            "--repo",
            fx.path().to_str().unwrap(),
            "--branch",
            branch,
        ]
        .map(str::to_owned);
        let path = super::manifest_path(fx.path(), branch).unwrap();
        super::run_job(&path, "live-unit", 123, || {
            assert_eq!(cli::run(fx.path(), &args), 3);
            assert!(!fx.path().join(".git/hook-ran").exists());
            Ok(())
        })
        .unwrap();
        assert_eq!(cli::run(fx.path(), &args), 0);
        assert!(fx.path().join(".git/hook-ran").is_file());
        assert_eq!(g(remote.path(), &["rev-parse", branch]), manifest.train_sha);
        let result = path.with_extension("push-result");
        assert!(std::fs::read_to_string(result)
            .unwrap()
            .ends_with("END ok\n"));
        let moved = fx.commit(&manifest.train_sha, "moved.txt", "moved\n");
        g(
            fx.path(),
            &["update-ref", &format!("refs/heads/{branch}"), &moved],
        );
        assert!(super::run_at(fx.path(), branch, Some(&manifest.train_sha))
            .unwrap_err()
            .contains("does not match observed head"));
        assert_eq!(g(remote.path(), &["rev-parse", branch]), manifest.train_sha);
    }
}
