//! `plangraph review --then-tests "<command>"`: the whole order of a hand-started writer in one
//! call. The review runs first; findings end the call before any test starts; only after a
//! passing reading does the test command run. Both facts are stored for the exact head in
//! `<git-common-dir>/reviews/order-<head>.json`, in the shape `review_order::tests_follow_review`
//! reads, so the upload can refuse any other order.
use pg_worker_core::review_order::{discard, store_review, store_tests};
use std::{path::Path, process::Command};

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

/// The commit the review is about, resolved once before the review starts.
pub(crate) fn pin(repo: &Path, head: &str) -> Result<String, String> {
    git(
        repo,
        &["rev-parse", "--verify", &format!("{head}^{{commit}}")],
    )
}

/// Store the verdict of a finished review and, after a passing one, run the tests on the
/// reviewed head. A review that found changes voids the order stored for the head.
/// Returns the exit code of the call.
pub(crate) fn finish(
    repo: &Path,
    pinned: &str,
    code: i32,
    dry_run: bool,
    tests: Option<&str>,
) -> Result<i32, String> {
    if dry_run {
        return Ok(code);
    }
    if code != 0 {
        discard(repo, pinned)?;
        if tests.is_some() {
            println!("ORDER head={pinned} tests=not-started: repair the findings, commit, call the same command again");
        }
        return Ok(code);
    }
    let head = git(repo, &["rev-parse", pinned])?;
    let base =
        git(repo, &["rev-parse", "--verify", "refs/remotes/origin/main"]).unwrap_or_default();
    store_review(
        repo,
        &head,
        &base,
        &format!("review-{}", &head[..12.min(head.len())]),
        now(),
    )?;
    let Some(command) = tests else {
        println!("ORDER head={head} review=recorded tests=not-requested");
        return Ok(0);
    };
    if git(repo, &["rev-parse", "HEAD"])? != head
        || !git(repo, &["status", "--porcelain", "--untracked-files=no"])?.is_empty()
    {
        return Err(format!(
            "this checkout is not the reviewed head {head} (it moved or changed during the review); check out {head} and call the same command again"
        ));
    }
    let started = now();
    let status = Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(repo)
        .status()
        .map_err(|e| format!("test command: {e}"))?;
    let passed = status.success();
    store_tests(repo, &head, passed, started)?;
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
    fn the_documented_steps_review_then_fast_checks_then_push_are_accepted() {
        let (dir, head) = repo();
        // Step 9: the review alone stores the verdict; the push then names the missing run.
        assert_eq!(finish(dir.path(), &head, 0, false, None), Ok(0));
        let error = check_push(dir.path(), &head).unwrap_err();
        assert!(error.contains("plangraph fast-checks"), "{error}");
        assert!(!error.contains("plangraph review"), "{error}");
        std::thread::sleep(std::time::Duration::from_millis(5));
        // Step 11: a red run of `fast-checks` refuses, the green run after it is accepted.
        pg_worker_core::review_order::record_run(dir.path(), &head, false, &[]);
        assert!(check_push(dir.path(), &head)
            .unwrap_err()
            .contains("no green test run"));
        pg_worker_core::review_order::record_run(dir.path(), &head, true, &["cargo test".into()]);
        assert_eq!(check_push(dir.path(), &head), Ok(()));
        // Without a verdict a run writes nothing and the push names the review.
        let (other, other_head) = repo();
        pg_worker_core::review_order::record_run(other.path(), &other_head, true, &[]);
        assert!(check_push(other.path(), &other_head)
            .unwrap_err()
            .contains("plangraph review"));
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
    fn a_checkout_that_moved_during_the_review_gets_no_test_run() {
        let (dir, head) = repo();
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
                "later\n\nWriter: claude-sonnet-5-6 session_fixture (test)",
            ],
        )
        .unwrap();
        let marker = dir.path().join("ran");
        let command = format!("touch {}", marker.display());
        let error = finish(dir.path(), &head, 0, false, Some(&command)).unwrap_err();
        assert!(error.contains("not the reviewed head"), "{error}");
        assert!(!marker.exists());
    }

    #[test]
    fn a_later_review_with_findings_voids_the_stored_order() {
        let (dir, head) = repo();
        assert_eq!(finish(dir.path(), &head, 0, false, Some("true")), Ok(0));
        assert_eq!(check_push(dir.path(), &head), Ok(()));
        assert_eq!(finish(dir.path(), &head, 1, false, Some("true")), Ok(1));
        assert!(check_push(dir.path(), &head)
            .unwrap_err()
            .contains("no verdict and green tests stored"));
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
