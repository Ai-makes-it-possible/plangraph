//! Replay of one failed `repository-guards` workflow step against the new head.
//!
//! The program that runs the guards is built from a commit of the protected `origin/main`, never
//! from the branch under test, so a branch cannot weaken the guards it is judged by.

use super::{one_failed_step, Check};
use pg_worker_core::host_command::capture;
use serde_json::Value;
use std::{path::Path, process::Command, time::Duration};

/// The one command line of the guard step. The replay accepts nothing else.
const COMMAND: &str = "ci repository-guards --base \"$PRECHECK_BASE\" --head \"$PRECHECK_HEAD\"";

/// Accept a job whose only failed step is the guard step, read from the workflow of the FAILED
/// head, and name step, command, that head and the protected program commit in the check.
pub(super) fn step(
    source: &str,
    job: &Value,
    name: &str,
    old_head: &str,
    program: &str,
) -> Option<Check> {
    use saphyr::{LoadableYamlNode, Yaml};
    if !one_failed_step(job) {
        return None;
    }
    let failed = job["steps"]
        .as_array()?
        .iter()
        .find(|step| step["conclusion"] == "failure")?["name"]
        .as_str()?;
    let docs = Yaml::load_from_str(source).ok()?;
    let jobs = docs.first()?.as_mapping_get("jobs")?.as_mapping()?;
    let mut same = jobs
        .values()
        .filter(|candidate| candidate.as_mapping_get("name").and_then(Yaml::as_str) == Some(name));
    let (Some(found), None) = (same.next(), same.next()) else {
        return None;
    };
    let mut matching = found
        .as_mapping_get("steps")?
        .as_sequence()?
        .iter()
        .filter(|step| {
            let named = step.as_mapping_get("name").and_then(Yaml::as_str);
            let run = step.as_mapping_get("run").and_then(Yaml::as_str);
            named == Some(failed)
                || (named.is_none()
                    && run
                        .and_then(|run| run.lines().next())
                        .map(|line| format!("Run {line}"))
                        == Some(failed.to_owned()))
        });
    let (Some(step), None) = (matching.next(), matching.next()) else {
        return None;
    };
    let run = step.as_mapping_get("run").and_then(Yaml::as_str)?;
    let mut calls = run
        .lines()
        .filter(|line| line.contains("repository-guards"));
    let (Some(line), None) = (calls.next(), calls.next()) else {
        return None;
    };
    let line = line.trim().strip_prefix("exec ").unwrap_or(line.trim());
    let (_, tail) = line.split_once(" -- ")?;
    (tail == COMMAND).then(|| {
        Check::Guard(vec![
            failed.to_owned(),
            COMMAND.to_owned(),
            old_head.to_owned(),
            program.to_owned(),
        ])
    })
}

/// The guard check of a failed job, from the workflow of the failed head and the protected main.
pub(super) fn select(checkout: &Path, failed_head: &str, job: &Value, name: &str) -> Option<Check> {
    let git = super::super::git::out;
    let source = git(
        checkout,
        &[
            "show",
            &format!("{failed_head}:.github/workflows/tests.yml"),
        ],
    )
    .unwrap_or_default();
    let program = protected_main(checkout).ok()?;
    step(&source, job, name, failed_head, &program)
}

/// Run the check against the checkout's head and say which program ran the guards.
pub(super) fn replay(checkout: &Path, parts: &[String], budget: Duration) -> Result<(), String> {
    let [step, _, _, program] = parts else {
        return Err("prior CI: invalid replay selector".into());
    };
    let head = super::super::git::out(checkout, &["rev-parse", "HEAD"])?;
    run(checkout, program, &head, budget)?;
    println!("prior CI replay passed: guard step {step} on {head} by the program of {program}");
    Ok(())
}

/// The tip of the protected `origin/main` of the repository this checkout was cloned from.
pub(super) fn protected_main(checkout: &Path) -> Result<String, String> {
    let git = super::super::git::out;
    git(
        checkout,
        &[
            "fetch",
            "-q",
            "origin",
            "+refs/remotes/origin/main:refs/replay/protected-main",
        ],
    )?;
    git(
        checkout,
        &[
            "rev-parse",
            "--verify",
            "refs/replay/protected-main^{commit}",
        ],
    )
}

/// The program commit must be a known commit contained in `origin/main`.
pub(super) fn on_main(checkout: &Path, commit: &str) -> Result<String, String> {
    let git = super::super::git::out;
    let full = git(
        checkout,
        &["rev-parse", "--verify", &format!("{commit}^{{commit}}")],
    )
    .map_err(|_| format!("prior CI: guard program commit {commit} is unknown"))?;
    protected_main(checkout)?;
    git(
        checkout,
        &[
            "merge-base",
            "--is-ancestor",
            &full,
            "refs/replay/protected-main",
        ],
    )
    .map_err(|_| format!("prior CI: guard program commit {full} is not on origin/main"))?;
    Ok(full)
}

/// A clean checkout of the verified program commit.
pub(super) fn program_checkout(
    checkout: &Path,
    commit: &str,
) -> Result<super::super::git::Checkout, String> {
    let full = on_main(checkout, commit)?;
    let program = super::super::git::Checkout::new(checkout, &full)?;
    clean_at(program.path(), &full)?;
    Ok(program)
}

/// The checkout holds exactly `commit` with no change.
pub(super) fn clean_at(dir: &Path, commit: &str) -> Result<(), String> {
    let git = super::super::git::out;
    if !git(dir, &["status", "--porcelain"])?.is_empty()
        || git(dir, &["rev-parse", "HEAD"])? != commit
    {
        return Err(format!(
            "prior CI: guard program checkout of {commit} is not clean"
        ));
    }
    Ok(())
}

/// The guard command: the program built from `manifest` runs against the repository in `cwd`.
pub(super) fn command(manifest: &Path, cwd: &Path, base: &str, head: &str) -> Command {
    let mut command = Command::new("cargo");
    command
        .args(["run", "--locked", "--quiet", "--manifest-path"])
        .arg(manifest)
        .args(["-p", "plangraph-cli", "--bin", "plangraph", "--"])
        .args(["ci", "repository-guards", "--base", base, "--head", head])
        // The changelog guard compares with the exact fetched main commit, not a ref this checkout lacks.
        .env("CHANGELOG_BASE", base)
        .current_dir(cwd);
    command
}

/// Run the guard of the protected program against the new head; exit 0 is required.
pub(super) fn run(
    checkout: &Path,
    program: &str,
    head: &str,
    budget: Duration,
) -> Result<(), String> {
    let source = program_checkout(checkout, program)?;
    let manifest = source.path().join("rust/Cargo.toml");
    let mut command = command(&manifest, checkout, program, head);
    crate::fast_checks::replay::scrub_test_env(&mut command);
    let _lease = pg_worker_core::writer_publish::policy_lease(source.path(), &mut command)?;
    pg_worker_core::priority::apply(&mut command, pg_worker_core::priority::Class::BUILD);
    run_command(&mut command, budget)
}

/// The command's exit status decides.
pub(super) fn run_command(command: &mut Command, budget: Duration) -> Result<(), String> {
    let output = capture(command, budget).map_err(|error| error.to_string())?;
    super::super::super::join_check::check_output(output)
}
