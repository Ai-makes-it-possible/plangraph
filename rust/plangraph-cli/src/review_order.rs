//! `plangraph review --then-tests "<command>"`: the whole order of a hand-started writer in one
//! call. The review runs first; findings end the call before any test starts; only after a
//! passing reading does the test command run. Both facts are stored for the exact head in
//! `<git-common-dir>/reviews/order-<head>.json`, in the shape `review_order::tests_follow_review`
//! reads, so the upload can refuse any other order.
use pg_worker_core::review_order::record_path;
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

/// Split the `--then-tests` option from the review arguments.
pub(crate) fn split_then_tests(args: &[String]) -> Result<(Vec<String>, Option<String>), String> {
    let mut rest = Vec::new();
    let mut tests = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--then-tests" {
            let command = iter.next().filter(|c| !c.trim().is_empty());
            tests = Some(command.ok_or("--then-tests needs a test command")?.clone());
        } else {
            rest.push(arg.clone());
        }
    }
    Ok((rest, tests))
}

fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn now() -> f64 {
    pg_worker_core::run::finalize::now()
}

fn write(path: &Path, record: &Value) -> Result<(), String> {
    let dir = path.parent().ok_or("order record has no directory")?;
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    crate::atomic::write(path, record.to_string().as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Store the verdict of a finished review and, after a passing one, run the tests.
/// Returns the exit code of the call.
pub(crate) fn finish(
    repo: &Path,
    head: &str,
    code: i32,
    dry_run: bool,
    tests: Option<&str>,
) -> Result<i32, String> {
    if dry_run || (code != 0 && tests.is_none()) {
        return Ok(code);
    }
    if code != 0 {
        println!("ORDER head={head} tests=not-started: repair the findings, commit, call the same command again");
        return Ok(code);
    }
    let head = git(repo, &["rev-parse", head])?;
    let path = record_path(repo, &head)?;
    let mut record = json!({"review": {"head": head, "verdict": "ACCEPT", "accepted_at": now()}});
    write(&path, &record)?;
    let Some(command) = tests else {
        println!("ORDER head={head} review=recorded tests=not-requested");
        return Ok(0);
    };
    let started = now();
    let status = Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(repo)
        .status()
        .map_err(|e| format!("test command: {e}"))?;
    let passed = status.success();
    record["fast_checks"] = json!({
        "head": head, "status": if passed { "passed" } else { "failed" }, "started_at": started,
    });
    write(&path, &record)?;
    println!(
        "ORDER head={head} tests={}",
        if passed { "passed" } else { "failed" }
    );
    Ok(if passed { 0 } else { 4 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::review_order::check_stored as check_push;

    fn repo() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        for args in [
            vec!["init", "-q"],
            vec![
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x\n\nWriter: claude-sonnet-5-6 session_fixture (test)",
            ],
        ] {
            git(dir.path(), &args).unwrap();
        }
        let head = git(dir.path(), &["rev-parse", "HEAD"]).unwrap();
        (dir, head)
    }

    #[test]
    fn findings_start_no_test_and_store_no_verdict() {
        let (dir, head) = repo();
        let marker = dir.path().join("ran");
        let command = format!("touch {}", marker.display());
        assert_eq!(finish(dir.path(), &head, 1, false, Some(&command)), Ok(1));
        assert!(!marker.exists());
        assert!(check_push(dir.path(), &head)
            .unwrap_err()
            .contains("review order"));
    }

    #[test]
    fn a_head_without_a_writer_line_is_refused_with_that_cause() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]).unwrap();
        git(
            dir.path(),
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x",
            ],
        )
        .unwrap();
        let head = git(dir.path(), &["rev-parse", "HEAD"]).unwrap();
        let error = check_push(dir.path(), &head).unwrap_err();
        assert!(
            error.contains("no Writer line, no reader can be chosen"),
            "{error}"
        );
    }

    #[test]
    fn a_passing_review_runs_the_tests_and_admits_the_push() {
        let (dir, head) = repo();
        assert_eq!(finish(dir.path(), &head, 0, false, Some("true")), Ok(0));
        assert_eq!(check_push(dir.path(), &head), Ok(()));
    }

    #[test]
    fn a_red_test_run_refuses_the_push() {
        let (dir, head) = repo();
        assert_eq!(finish(dir.path(), &head, 0, false, Some("false")), Ok(4));
        assert!(check_push(dir.path(), &head).is_err());
    }

    #[test]
    fn a_review_without_tests_refuses_the_push_and_names_the_command() {
        let (dir, head) = repo();
        assert_eq!(finish(dir.path(), &head, 0, false, None), Ok(0));
        assert!(check_push(dir.path(), &head)
            .unwrap_err()
            .contains("plangraph fast-checks"));
    }

    #[test]
    fn the_option_is_split_from_the_review_arguments() {
        let args: Vec<String> = ["--head", "H", "--then-tests", "cargo test"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            split_then_tests(&args).unwrap(),
            (vec!["--head".into(), "H".into()], Some("cargo test".into()))
        );
        assert!(split_then_tests(&["--then-tests".to_owned()]).is_err());
    }
}
