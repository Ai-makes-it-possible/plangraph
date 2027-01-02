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
    let missing = |what: &str, command: &str| {
        Err(format!("review order: {what} for {head}; run `{command}`"))
    };
    let reviewed = reviewed_head(record, head);
    if record["review_status"] == "deferred_to_batch_seat" && record["review"]["head"] != reviewed {
        return missing("the review is deferred, no verdict", REVIEW_COMMAND);
    }
    if rows(record, reviewed).next().is_none() {
        return missing("no verdict of the reviewer", REVIEW_COMMAND);
    }
    let current = &record["review"];
    if (current["head"] == reviewed && current["verdict"] != "ACCEPT")
        || !rows(record, reviewed).any(|row| row["verdict"] == "ACCEPT")
    {
        return missing(
            &format!("the verdict of {reviewed} is not ACCEPT"),
            REVIEW_COMMAND,
        );
    }
    let Some(verdict) = verdict_time(record, reviewed) else {
        return missing(
            "the verdict has no time (a record from before the review order); repeat the review of this head, then the test run",
            REVIEW_COMMAND,
        );
    };
    let tests = &record["fast_checks"];
    if tests["head"] != head || tests["status"] != "passed" {
        return missing("no green test run", TEST_COMMAND);
    }
    match seconds(&tests["started_at"]) {
        Some(started) if (started * 1000.0).floor() >= (verdict * 1000.0).floor() => Ok(()),
        Some(_) => missing(
            "the green test run started before the verdict",
            TEST_COMMAND,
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

/// Refuse a hand-started writer's upload of `head` without the stored order for exactly this head.
pub fn check_stored(repo: &std::path::Path, head: &str) -> Result<(), String> {
    check_writer_lines(repo, head)?;
    let path = record_path(repo, head)?;
    let text = std::fs::read_to_string(&path).map_err(|_| {
        format!("review order: no verdict and green tests stored for {head}; run `plangraph review --repo . --head {head} --then-tests '<test command>'`")
    })?;
    let record: Value = serde_json::from_str(&text)
        .map_err(|e| format!("review order: {}: {e}", path.display()))?;
    tests_follow_review(&record, head)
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
