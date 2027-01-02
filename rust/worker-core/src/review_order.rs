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
    // A hand-started writer recovers with the combined command wherever a new review is needed.
    let review_command = if test_command == THEN_TESTS_COMMAND {
        THEN_TESTS_COMMAND
    } else {
        REVIEW_COMMAND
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
        return missing("no green test run", test_command);
    }
    match seconds(&tests["started_at"]) {
        Some(started) if (started * 1000.0).floor() >= (verdict * 1000.0).floor() => Ok(()),
        Some(_) => missing(
            "the green test run started before the verdict",
            test_command,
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

/// Whether a commit message names its writer: a `Writer: <model> <id>` line.
pub fn has_writer_line(message: &str) -> bool {
    message.lines().any(|line| {
        line.strip_prefix("Writer: ")
            .is_some_and(|rest| rest.split_whitespace().count() >= 2)
    })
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
        if !has_writer_line(&message) {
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

/// The file of the lane reservation of `branch_ref`, next to the order records.
fn reservation_path(
    repo: &std::path::Path,
    branch_ref: &str,
) -> Result<std::path::PathBuf, String> {
    let order = record_path(repo, "reservation")?;
    let directory = order.parent().ok_or("review order: no directory")?;
    let name: String = branch_ref
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Ok(directory.join(format!("lane-{name}.json")))
}

/// The spawner records the admitted base of a fresh lane before its reservation push: the one
/// push that carries no writer commit. The file is written with mode 0600.
pub fn store_reservation(
    repo: &std::path::Path,
    branch_ref: &str,
    base: &str,
    run_id: &str,
) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = reservation_path(repo, branch_ref)?;
    let directory = path.parent().ok_or("review order: no directory")?;
    std::fs::create_dir_all(directory).map_err(|e| format!("{}: {e}", directory.display()))?;
    let temp = directory.join(format!("lane.{}.tmp", std::process::id()));
    let record =
        serde_json::json!({"version": 1, "run_id": run_id, "branch": branch_ref, "base": base});
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temp)
        .map_err(|e| format!("{}: {e}", temp.display()))?;
    file.write_all(record.to_string().as_bytes())
        .map_err(|e| format!("{}: {e}", temp.display()))?;
    std::fs::rename(&temp, &path).map_err(|e| format!("{}: {e}", path.display()))
}

/// True for exactly the reservation push of a fresh lane: the stored record (ours, not writable
/// by others) names this branch, the pushed head is its admitted base, and the remote branch
/// does not exist yet. A missing or unreadable record, or anything else, is not a reservation.
pub fn reservation_covers(
    repo: &std::path::Path,
    branch_ref: &str,
    head: &str,
    remote_oid: &str,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    if remote_oid.is_empty() || !remote_oid.bytes().all(|b| b == b'0') {
        return false;
    }
    let Ok(path) = reservation_path(repo, branch_ref) else {
        return false;
    };
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return false;
    };
    // SAFETY: geteuid reads the calling process identity and takes no pointers.
    let mine = meta.uid() == unsafe { libc::geteuid() };
    if !meta.is_file() || !mine || meta.mode() & 0o022 != 0 || meta.len() > 4096 {
        return false;
    }
    let Some(record) = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    else {
        return false;
    };
    record["version"] == 1 && record["branch"] == branch_ref && record["base"] == head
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
    let mut record = load(repo, head)?.ok_or_else(|| {
        format!("review order: no verdict stored for {head}; run `{REVIEW_COMMAND}`")
    })?;
    record["fast_checks"] = serde_json::json!({"head": head,
        "status": if passed { "passed" } else { "failed" }, "started_at": started_at});
    write_order(repo, head, &record)
}

/// Remove a stored order: a later review of the head found changes, so the old verdict is void.
pub fn discard(repo: &std::path::Path, head: &str) -> Result<(), String> {
    remove_file(&record_path(repo, head)?)
}

/// The reservation record lives for the one launcher push only: remove it, whatever happened.
pub fn discard_reservation(repo: &std::path::Path, branch_ref: &str) -> Result<(), String> {
    remove_file(&reservation_path(repo, branch_ref)?)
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
        return Err(format!("review order: no verdict and green tests stored for {head}; run `{THEN_TESTS_COMMAND}`"));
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

    #[test]
    fn a_writer_line_needs_a_model_and_an_id() {
        assert!(has_writer_line(
            "subject\n\nWriter: claude-sonnet-5-6 session_1 (lane)\nClaude-Session: x"
        ));
        assert!(!has_writer_line("subject\n\nClaude-Session: x"));
        assert!(!has_writer_line("subject\n\nWriter: claude-sonnet-5-6"));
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
        assert!(error.contains("no green test run") && error.contains("--then-tests"));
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
    fn only_the_reservation_of_a_fresh_lane_needs_no_order() {
        let (dir, head) = repo();
        let zero = "0".repeat(40);
        let branch = "refs/heads/lane/topic";
        assert!(
            !reservation_covers(dir.path(), branch, &head, &zero),
            "no record"
        );
        store_reservation(dir.path(), branch, &head, "run-1").unwrap();
        assert!(reservation_covers(dir.path(), branch, &head, &zero));
        assert!(
            !reservation_covers(dir.path(), branch, "f".repeat(40).as_str(), &zero),
            "one commit more"
        );
        assert!(
            !reservation_covers(dir.path(), branch, &head, &head),
            "the remote branch exists"
        );
        assert!(
            !reservation_covers(dir.path(), "refs/heads/lane/other", &head, &zero),
            "another branch"
        );
        let path = reservation_path(dir.path(), branch).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o666))
            .unwrap();
        assert!(
            !reservation_covers(dir.path(), branch, &head, &zero),
            "writable by others"
        );
        discard_reservation(dir.path(), branch).unwrap();
        discard_reservation(dir.path(), branch).unwrap();
        assert!(!path.exists());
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
