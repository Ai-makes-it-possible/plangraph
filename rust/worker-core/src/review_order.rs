//! The order of every writer (AGENTS.md, "The order of every writer"): own review, repair,
//! then tests, then upload. One check over the spawner run record serves the upload and the
//! land replay: a head is admitted only when the record holds a verdict of the review for
//! exactly this head and a green test run that started after that verdict.
use serde_json::Value;

/// The command that supplies a missing or older verdict.
pub const REVIEW_COMMAND: &str = "plangraph review --repo . --head HEAD";
/// The command that supplies a missing or older green test run after the verdict.
pub const TEST_COMMAND: &str = "plangraph fast-checks --owned-worktree";

/// The one command that repeats the review and then the tests on the same head.
pub const THEN_TESTS_COMMAND: &str =
    "plangraph review --repo . --head HEAD --then-tests 'plangraph fast-checks --owned-worktree'";

/// Seconds since the epoch from a number or an RFC 3339 string.
fn seconds(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite()).or_else(|| {
        let time = chrono::DateTime::parse_from_rfc3339(value.as_str()?).ok()?;
        Some(time.timestamp_micros() as f64 / 1_000_000.0)
    })
}

/// The head the verdict covers: this head, or the reviewed head of an accepted small check fix.
fn reviewed_head<'a>(record: &'a Value, head: &'a str) -> &'a str {
    match (
        record["accepted_check_fix"]["head"] == head,
        record["accepted_check_fix"]["reviewed_head"].as_str(),
    ) {
        (true, Some(reviewed)) => reviewed,
        _ => head,
    }
}

/// The verdict rows of the reviewed head: the current review, then the stored rounds.
fn rows<'a>(record: &'a Value, reviewed: &'a str) -> impl Iterator<Item = &'a Value> {
    std::iter::once(&record["review"])
        .chain(record["reviews"].as_array().into_iter().flatten())
        .filter(move |row| row["head"] == reviewed)
}

/// When the last accepting verdict ended: the latest time on its row or its seats.
fn verdict_time(record: &Value, reviewed: &str) -> Option<f64> {
    rows(record, reviewed)
        .filter(|row| row["verdict"] == "ACCEPT")
        .flat_map(|row| {
            let seats = row["seats"].as_array().into_iter().flatten();
            std::iter::once(row).chain(seats)
        })
        .filter_map(|row| seconds(&row["accepted_at"]))
        .reduce(f64::max)
}

/// Refuse a head whose record lacks an ACCEPT for it, or whose green run did not start after it.
pub fn tests_follow_review(record: &Value, head: &str) -> Result<(), String> {
    order(record, head, TEST_COMMAND)
}

/// True when the record's current ACCEPT names `head` itself or the head its accepted check
/// fix was reviewed at.
pub fn accept_covers(record: &Value, head: &str) -> bool {
    record["review"]["verdict"] == "ACCEPT"
        && record["review"]["head"] == reviewed_head(record, head)
}

/// A record from before the order: its verdict or its green run has no time. The drivers treat
/// that order as unknown and review exactly this head again, then run the tests, then push.
pub fn evidence_unknown(record: &Value, head: &str) -> bool {
    verdict_time(record, reviewed_head(record, head)).is_none()
        || seconds(&record["fast_checks"]["started_at"]).is_none()
}

fn order(record: &Value, head: &str, test_command: &str) -> Result<(), String> {
    // The refusal names the one command that is missing: the review, or the test run after it.
    let review_command = REVIEW_COMMAND;
    let tests_command = if test_command == THEN_TESTS_COMMAND {
        TEST_COMMAND
    } else {
        test_command
    };
    let missing = |what: &str, command: &str| {
        Err(format!("review order: {what} for {head}; run `{command}`"))
    };
    let reviewed = reviewed_head(record, head);
    if record["review_status"] == "deferred_to_batch_seat" && record["review"]["head"] != reviewed {
        return missing("the review is deferred, no verdict", review_command);
    }
    if rows(record, reviewed).next().is_none() {
        return missing("no verdict of the reviewer", review_command);
    }
    let current = &record["review"];
    if (current["head"] == reviewed && current["verdict"] != "ACCEPT")
        || !rows(record, reviewed).any(|row| row["verdict"] == "ACCEPT")
    {
        return missing(
            &format!("the verdict of {reviewed} is not ACCEPT"),
            review_command,
        );
    }
    let Some(verdict) = verdict_time(record, reviewed) else {
        return missing(
            "the verdict has no time (a record from before the review order); repeat the review of this head, then the test run",
            review_command,
        );
    };
    let tests = &record["fast_checks"];
    if tests["head"] != head || tests["status"] != "passed" {
        return missing("no green test run", tests_command);
    }
    match seconds(&tests["started_at"]) {
        Some(started) if (started * 1000.0).floor() >= (verdict * 1000.0).floor() => Ok(()),
        Some(_) => missing(
            "the green test run started before the verdict",
            tests_command,
        ),
        None => missing(
            "the green test run has no start time (a record from before the review order); repeat the review and the test run on this head, the code stays as it is, or resume the spawner run so its push repeats them",
            THEN_TESTS_COMMAND,
        ),
    }
}

/// The stored order record of `head` in `repo`: `<git-common-dir>/reviews/order-<head>.json`.
pub fn record_path(repo: &std::path::Path, head: &str) -> Result<std::path::PathBuf, String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err("review order: cannot locate the git directory".into());
    }
    let common = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    Ok(std::path::PathBuf::from(common)
        .join("reviews")
        .join(format!("order-{head}.json")))
}

/// Refuse a head whose own commits (not those of `origin/main`) lack a Writer line. Without it
/// no reader of another family can be chosen, and the refusal must say so.
pub fn check_writer_lines(repo: &std::path::Path, head: &str) -> Result<(), String> {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let commits = git(&["rev-list", "--no-merges", head, "^refs/remotes/origin/main"])
        .or_else(|| git(&["rev-list", "--no-merges", "-1", head]))
        .unwrap_or_default();
    for commit in commits.split_whitespace() {
        let message = git(&["log", "-1", "--format=%B", commit]).unwrap_or_default();
        if !crate::writer_result::has_writer_trailer(repo, &message).unwrap_or(false) {
            return Err(format!(
                "no Writer line, no reader can be chosen: commit {commit} names no writer; put `Writer: claude-<model> <run or session id> (<note>)` into the last paragraph of its message"
            ));
        }
    }
    Ok(())
}

/// Read the stored order record of `head`: `None` when none was stored.
pub fn load(repo: &std::path::Path, head: &str) -> Result<Option<Value>, String> {
    let path = record_path(repo, head)?;
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(None);
    };
    let record: Value = serde_json::from_str(&text)
        .map_err(|e| format!("review order: {}: {e}", path.display()))?;
    if record["version"] != 1 || record["head"] != head {
        return Err(format!(
            "review order: {} is not a version 1 record of {head}",
            path.display()
        ));
    }
    Ok(Some(record))
}

/// The additional refusal of the pre-push hook: the commits the push adds beyond what the
/// remote has need the stored order of `head`. A push of `head` that is already the remote's
/// branch tip (`remote_oid`, given by Git for the real destination) or its ancestor, or that is
/// hosted main or its ancestor, adds no commit and has nothing to check. The remote's own answer
/// decides (`git ls-remote`, bounded), never a local remote-tracking ref; no answer counts as
/// commits added.
pub fn check_push(
    repo: &std::path::Path,
    remote: &str,
    remote_oid: &str,
    head: &str,
) -> Result<(), String> {
    let git = |args: &[&str]| {
        let mut command = std::process::Command::new("git");
        command
            .arg("-C")
            .arg(repo)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0");
        crate::host_command::capture(&mut command, std::time::Duration::from_secs(20)).ok()
    };
    let ancestor = |of: &str| {
        git(&["merge-base", "--is-ancestor", head, of]).is_some_and(|out| out.status.success())
    };
    if !remote_oid.bytes().all(|b| b == b'0') && ancestor(remote_oid) {
        return Ok(());
    }
    let url = git(&["remote", "get-url", "--push", remote])
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .unwrap_or_else(|| remote.to_owned());
    let tip = git(&["ls-remote", "--exit-code", &url, "refs/heads/main"])
        .filter(|out| out.status.success())
        .and_then(|out| {
            String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .next()
                .filter(|oid| oid.len() >= 40 && oid.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(str::to_owned)
        });
    match tip {
        Some(tip) if ancestor(&tip) => Ok(()),
        Some(_) => check_stored(repo, head),
        None => check_stored(repo, head).map_err(|e| {
            format!("{e} (the remote gave no answer about hosted main, so the push counts as adding commits)")
        }),
    }
}

/// The only writer of the order file: replace it atomically.
fn write_order(repo: &std::path::Path, head: &str, record: &Value) -> Result<(), String> {
    let path = record_path(repo, head)?;
    let directory = path.parent().ok_or("review order: no directory")?;
    std::fs::create_dir_all(directory).map_err(|e| format!("{}: {e}", directory.display()))?;
    let temp = directory.join(format!("order-{head}.{}.tmp", std::process::id()));
    std::fs::write(&temp, record.to_string()).map_err(|e| format!("{}: {e}", temp.display()))?;
    std::fs::rename(&temp, &path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Store the verdict of a review that accepted `head`; an older verdict and its tests are gone.
pub fn store_review(
    repo: &std::path::Path,
    head: &str,
    base: &str,
    run_id: &str,
    accepted_at: f64,
) -> Result<(), String> {
    write_order(
        repo,
        head,
        &serde_json::json!({"version": 1, "head": head, "base": base,
            "review": {"head": head, "run_id": run_id, "verdict": "ACCEPT", "accepted_at": accepted_at}}),
    )
}

/// Store the test run of `head`, which follows the stored verdict.
pub fn store_tests(
    repo: &std::path::Path,
    head: &str,
    passed: bool,
    started_at: f64,
) -> Result<(), String> {
    store_tests_run(repo, head, passed, started_at, &[])
}

/// [`store_tests`] with the labels of the checks that ran.
pub fn store_tests_run(
    repo: &std::path::Path,
    head: &str,
    passed: bool,
    started_at: f64,
    commands: &[String],
) -> Result<(), String> {
    let mut record = load(repo, head)?.ok_or_else(|| {
        format!("review order: no verdict stored for {head}; run `{REVIEW_COMMAND}`")
    })?;
    record["fast_checks"] = serde_json::json!({"head": head,
        "status": if passed { "passed" } else { "failed" }, "started_at": started_at,
        "commands": commands});
    write_order(repo, head, &record)
}

static RUN_STARTED: std::sync::OnceLock<f64> = std::sync::OnceLock::new();

/// Note the wall-clock start of this process's check run (the first call counts).
pub fn note_run_start() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let _ = RUN_STARTED.set(now);
}

/// `plangraph fast-checks` ran for `head`: write its result into the order record of the head,
/// when a verdict is stored for it. Without one nothing is written and the upload names the
/// review as the missing command.
pub fn record_run(repo: &std::path::Path, head: &str, passed: bool, commands: &[String]) {
    if !matches!(load(repo, head), Ok(Some(_))) {
        return;
    }
    let started = RUN_STARTED.get().copied().unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64())
    });
    if let Err(error) = store_tests_run(repo, head, passed, started, commands) {
        eprintln!("fast-checks: {error}");
    }
}

/// Remove a stored order: a later review of the head found changes, so the old verdict is void.
pub fn discard(repo: &std::path::Path, head: &str) -> Result<(), String> {
    remove_file(&record_path(repo, head)?)
}

/// A file that is already gone is removed; any other failure is reported.
fn remove_file(path: &std::path::Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("review order: {}: {e}", path.display())),
    }
}

/// A driver's upload: check the run record, then store its order for the hook to read.
pub fn store_from_record(repo: &std::path::Path, run: &Value, head: &str) -> Result<(), String> {
    tests_follow_review(run, head)?;
    let reviewed = reviewed_head(run, head);
    let accepted_at = verdict_time(run, reviewed).ok_or("review order: verdict has no time")?;
    let mut record = serde_json::json!({"version": 1, "head": head, "base": run["base_sha"],
        "review": {"head": reviewed, "run_id": run["review"]["run_id"], "verdict": "ACCEPT",
            "accepted_at": accepted_at},
        "fast_checks": {"head": head, "status": "passed",
            "started_at": run["fast_checks"]["started_at"]}});
    if reviewed != head {
        record["accepted_check_fix"] = serde_json::json!({"head": head, "reviewed_head": reviewed});
    }
    write_order(repo, head, &record)
}

/// Refuse an upload of `head` without the stored order for exactly this head.
pub fn check_stored(repo: &std::path::Path, head: &str) -> Result<(), String> {
    check_writer_lines(repo, head)?;
    let Some(record) = load(repo, head)? else {
        return Err(format!("review order: no verdict and green tests stored for {head}; run `{REVIEW_COMMAND}`, then `{TEST_COMMAND}`"));
    };
    order(&record, head, THEN_TESTS_COMMAND)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn record(verdict: f64, started: f64) -> Value {
        json!({
            "review": {"head": HEAD, "verdict": "ACCEPT", "accepted_at": verdict},
            "fast_checks": {"head": HEAD, "status": "passed", "started_at": started},
        })
    }

    fn repo() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}");
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        git(&["init", "-q"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x\n\nWriter: claude-sonnet-5-6 session_fixture (test)",
        ]);
        let head = git(&["rev-parse", "HEAD"]);
        (dir, head)
    }

    #[test]
    fn a_driver_upload_stores_the_order_the_hook_reads() {
        let (dir, head) = repo();
        assert!(check_stored(dir.path(), &head)
            .unwrap_err()
            .contains("no verdict and green tests stored"));
        store_from_record(dir.path(), &record(10.0, 11.0), &head).unwrap_err();
        let mut run = record(10.0, 11.0);
        run["review"]["head"] = json!(head);
        run["fast_checks"]["head"] = json!(head);
        store_from_record(dir.path(), &run, &head).unwrap();
        assert_eq!(check_stored(dir.path(), &head), Ok(()));
        assert_eq!(load(dir.path(), &head).unwrap().unwrap()["version"], 1);
    }

    #[test]
    fn a_new_verdict_voids_the_stored_tests_and_a_discard_removes_the_order() {
        let (dir, head) = repo();
        store_review(dir.path(), &head, "base", "run-1", 10.0).unwrap();
        store_tests(dir.path(), &head, true, 11.0).unwrap();
        assert_eq!(check_stored(dir.path(), &head), Ok(()));
        store_review(dir.path(), &head, "base", "run-2", 12.0).unwrap();
        let error = check_stored(dir.path(), &head).unwrap_err();
        assert!(error.contains("no green test run") && error.contains("plangraph fast-checks"));
        discard(dir.path(), &head).unwrap();
        assert!(load(dir.path(), &head).unwrap().is_none());
    }

    #[test]
    fn a_record_from_before_the_order_is_unknown() {
        let mut old = record(10.0, 11.0);
        assert!(!evidence_unknown(&old, HEAD));
        old["fast_checks"]["started_at"] = Value::Null;
        assert!(evidence_unknown(&old, HEAD));
        old["fast_checks"]["started_at"] = json!(11.0);
        old["review"]["accepted_at"] = Value::Null;
        assert!(evidence_unknown(&old, HEAD));
    }

    #[test]
    fn an_accept_of_the_parent_covers_its_accepted_check_fix_descendant() {
        let mut old = record(10.0, 11.0);
        old["accepted_check_fix"] = json!({"head": "desc", "reviewed_head": HEAD});
        assert!(accept_covers(&old, "desc") && accept_covers(&old, HEAD));
        assert!(!accept_covers(&old, "other"));
        old["fast_checks"]["started_at"] = Value::Null;
        assert!(evidence_unknown(&old, "desc"));
    }

    #[test]
    fn a_push_that_adds_no_commit_is_told_by_the_remote_only() {
        let (dir, head) = repo();
        let git = |dir: &std::path::Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        let zero = "0".repeat(40);
        let remote = tempfile::tempdir().unwrap();
        git(remote.path(), &["init", "-q", "--bare"]);
        let url = remote.path().to_str().unwrap();
        git(
            dir.path(),
            &["push", "-q", url, &format!("{head}:refs/heads/main")],
        );
        assert!(check_push(dir.path(), url, &zero, &head).is_ok());
        git(
            dir.path(),
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@e.invalid",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "more\n\nWriter: claude-x s (t)",
            ],
        );
        let more = git(dir.path(), &["rev-parse", "HEAD"]);
        assert!(check_push(dir.path(), url, &zero, &more)
            .unwrap_err()
            .contains("review order"));
        // A branch tip the remote reports that contains the head adds nothing.
        assert!(check_push(dir.path(), url, &more, &head).is_ok());
        // A forged local remote-tracking ref changes nothing.
        git(
            dir.path(),
            &["update-ref", "refs/remotes/origin/main", &more],
        );
        assert!(check_push(dir.path(), url, &zero, &more).is_err());
        let err = check_push(dir.path(), "/nonexistent/remote", &zero, &head).unwrap_err();
        assert!(err.contains("no answer"), "{err}");
    }

    #[test]
    fn tests_after_the_verdict_pass() {
        assert_eq!(tests_follow_review(&record(10.0, 11.0), HEAD), Ok(()));
    }

    #[test]
    fn tests_before_the_verdict_refuse_and_name_the_command() {
        let error = tests_follow_review(&record(10.0, 9.0), HEAD).unwrap_err();
        assert!(error.contains("started before the verdict") && error.contains(TEST_COMMAND));
    }

    #[test]
    fn a_missing_verdict_refuses_with_the_review_command() {
        let mut record = record(10.0, 11.0);
        record["review"] = Value::Null;
        let error = tests_follow_review(&record, HEAD).unwrap_err();
        assert!(error.contains("no verdict") && error.contains(REVIEW_COMMAND));
    }

    #[test]
    fn a_verdict_of_another_head_refuses() {
        let mut record = record(10.0, 11.0);
        record["review"]["head"] = json!("b".repeat(40));
        assert!(tests_follow_review(&record, HEAD).is_err());
    }

    #[test]
    fn a_request_for_changes_and_a_deferred_review_refuse() {
        let mut changes = record(10.0, 11.0);
        changes["review"]["verdict"] = json!("REQUEST_CHANGES");
        assert!(tests_follow_review(&changes, HEAD).is_err());
        let mut deferred = record(10.0, 11.0);
        deferred["review"] = Value::Null;
        deferred["review_status"] = json!("deferred_to_batch_seat");
        assert!(tests_follow_review(&deferred, HEAD)
            .unwrap_err()
            .contains("deferred"));
    }

    #[test]
    fn a_run_without_start_time_or_for_another_head_refuses() {
        let mut untimed = record(10.0, 11.0);
        untimed["fast_checks"]["started_at"] = Value::Null;
        assert!(tests_follow_review(&untimed, HEAD)
            .unwrap_err()
            .contains("no start time"));
        let error = tests_follow_review(&untimed, HEAD).unwrap_err();
        assert!(
            error.contains("repeat") && error.contains("--then-tests"),
            "{error}"
        );
        let mut other = record(10.0, 11.0);
        other["fast_checks"]["head"] = json!("c".repeat(40));
        assert!(tests_follow_review(&other, HEAD).is_err());
    }

    #[test]
    fn the_last_seat_of_a_group_sets_the_verdict_time() {
        let mut grouped = record(10.0, 11.0);
        grouped["review"]["seats"] = json!([{"accepted_at": 10.0}, {"accepted_at": 12.0}]);
        assert!(tests_follow_review(&grouped, HEAD).is_err());
    }

    #[test]
    fn a_small_check_fix_keeps_the_verdict_of_the_reviewed_head() {
        let fixed = "d".repeat(40);
        let mut record = record(10.0, 11.0);
        record["fast_checks"]["head"] = json!(fixed);
        record["accepted_check_fix"] = json!({"head": fixed, "reviewed_head": HEAD});
        assert_eq!(tests_follow_review(&record, &fixed), Ok(()));
    }
}
