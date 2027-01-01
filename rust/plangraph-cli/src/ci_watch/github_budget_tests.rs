use super::*;
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;

fn out(code: i32, stdout: &str, stderr: &str) -> Output {
    Output {
        status: ExitStatus::from_raw(code << 8),
        stdout: stdout.as_bytes().to_vec(),
        stderr: stderr.as_bytes().to_vec(),
    }
}

fn answer(etag: &str, link: &str, body: &str) -> Output {
    let link = if link.is_empty() {
        String::new()
    } else {
        format!("{link}\r\n")
    };
    out(
        0,
        &format!("HTTP/2.0 200 OK\r\nEtag: {etag}\r\n{link}\r\n{body}"),
        "",
    )
}

const NOT_MODIFIED: &str = "HTTP/2.0 304 Not Modified\r\nEtag: \"a\"\r\n\r\n";

#[test]
fn an_unchanged_answer_is_read_from_the_stored_body_with_the_stored_etag() {
    let dir = tempfile::tempdir().unwrap();
    let mut calls: Vec<Vec<String>> = Vec::new();
    let mut first = |args: &[&str]| {
        calls.push(args.iter().map(|a| a.to_string()).collect());
        Ok(answer("\"a\"", "", "[1]"))
    };
    let reply = fetch(dir.path(), "repos/o/r/pulls", 10, &mut first).unwrap();
    assert_eq!(reply.body, "[1]");
    assert_eq!(calls[0], ["api", "-i", "repos/o/r/pulls"]);
    let mut second = |args: &[&str]| {
        calls.push(args.iter().map(|a| a.to_string()).collect());
        Ok(out(1, NOT_MODIFIED, ""))
    };
    let reply = fetch(dir.path(), "repos/o/r/pulls", 20, &mut second).unwrap();
    assert_eq!(reply.body, "[1]");
    assert_eq!(
        calls[1],
        ["api", "-i", "-H", "If-None-Match: \"a\"", "repos/o/r/pulls"]
    );
}

#[test]
fn a_changed_answer_replaces_the_stored_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut run = |_: &[&str]| Ok(answer("\"a\"", "", "[1]"));
    fetch(dir.path(), "repos/o/r/x", 1, &mut run).unwrap();
    let mut run = |_: &[&str]| Ok(answer("\"b\"", "", "[2]"));
    assert_eq!(
        fetch(dir.path(), "repos/o/r/x", 2, &mut run).unwrap().body,
        "[2]"
    );
    let mut run = |args: &[&str]| {
        assert!(args.contains(&"If-None-Match: \"b\""), "{args:?}");
        Ok(out(1, NOT_MODIFIED, ""))
    };
    assert_eq!(
        fetch(dir.path(), "repos/o/r/x", 3, &mut run).unwrap().body,
        "[2]"
    );
}

#[test]
fn a_conditional_call_gh_cannot_read_is_repeated_without_the_condition() {
    let dir = tempfile::tempdir().unwrap();
    let mut run = |_: &[&str]| Ok(answer("\"a\"", "", "[1]"));
    fetch(dir.path(), "repos/o/r/x", 1, &mut run).unwrap();
    let mut seen = 0;
    let mut run = |args: &[&str]| {
        seen += 1;
        if args.contains(&"-H") {
            Ok(out(1, "", "gh: unexpected"))
        } else {
            Ok(answer("\"c\"", "", "[3]"))
        }
    };
    assert_eq!(
        fetch(dir.path(), "repos/o/r/x", 2, &mut run).unwrap().body,
        "[3]"
    );
    assert_eq!(seen, 2);
}

#[test]
fn a_not_modified_answer_without_a_stored_body_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut run = |_: &[&str]| Ok(out(1, NOT_MODIFIED, ""));
    assert!(fetch(dir.path(), "repos/o/r/x", 1, &mut run).is_err());
}

#[test]
fn an_unreadable_answer_is_an_error_and_nothing_is_stored() {
    let dir = tempfile::tempdir().unwrap();
    let mut run = |_: &[&str]| Ok(out(1, "HTTP/2.0 404 Not Found\r\n\r\n{}", "gh: Not Found"));
    assert_eq!(
        fetch(dir.path(), "repos/o/r/x", 1, &mut run).unwrap_err(),
        "gh request failed (details suppressed)"
    );
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[test]
fn a_next_page_is_reported_and_a_long_listing_is_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let link = "Link: <https://api.github.com/x?page=2>; rel=\"next\"";
    let mut run = |_: &[&str]| Ok(answer("\"a\"", link, "[1]"));
    assert!(fetch(dir.path(), "repos/o/r/x", 1, &mut run).unwrap().more);
    assert!(!long_listing(dir.path(), "repos/o/r/x", 1));
    mark_long(dir.path(), "repos/o/r/x", 1);
    assert!(long_listing(dir.path(), "repos/o/r/x", 100));
    assert!(!long_listing(dir.path(), "repos/o/r/x", 1000));
}

#[test]
fn a_completed_attempt_and_its_jobs_are_read_once_and_an_unfinished_one_is_not_kept_final() {
    let dir = tempfile::tempdir().unwrap();
    let attempt = "repos/o/r/actions/runs/7/attempts/2";
    let jobs = "repos/o/r/actions/runs/7/attempts/2/jobs?per_page=100";
    let mut calls = 0;
    let mut run = |args: &[&str]| {
        calls += 1;
        Ok(if args.last() == Some(&attempt) {
            answer("\"a\"", "", "{\"status\":\"completed\"}")
        } else {
            answer(
                "\"b\"",
                "",
                "{\"total_count\":1,\"jobs\":[{\"status\":\"completed\"}]}",
            )
        })
    };
    fetch(dir.path(), attempt, 1, &mut run).unwrap();
    fetch(dir.path(), jobs, 1, &mut run).unwrap();
    fetch(dir.path(), attempt, 2, &mut run).unwrap();
    fetch(dir.path(), jobs, 2, &mut run).unwrap();
    assert_eq!(calls, 2);
    let mut run = |_: &[&str]| Ok(answer("\"c\"", "", "{\"status\":\"in_progress\"}"));
    let open = "repos/o/r/actions/runs/8/attempts/1";
    fetch(dir.path(), open, 1, &mut run).unwrap();
    assert!(!dir.path().join(format!("imm-{}", key(open))).exists());
}

#[test]
fn only_completed_attempts_and_commit_objects_are_immutable() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let done = "{\"status\":\"completed\"}";
    let sha = "a".repeat(40);
    assert!(immutable(
        d,
        "repos/o/r/actions/runs/1/attempts/3",
        done,
        false
    ));
    assert!(!immutable(
        d,
        "repos/o/r/actions/runs/1/attempts/3",
        "{\"status\":\"queued\"}",
        false
    ));
    assert!(!immutable(d, "repos/o/r/actions/runs/1", done, false));
    assert!(!immutable(
        d,
        "repos/o/r/actions/runs/1/jobs?filter=latest",
        done,
        false
    ));
    assert!(immutable(
        d,
        &format!("repos/o/r/git/commits/{sha}"),
        "{}",
        false
    ));
    let some = "{\"total_count\":2,\"jobs\":[{\"status\":\"completed\"}]}";
    assert!(!immutable(
        d,
        "repos/o/r/actions/runs/1/attempts/3/jobs",
        some,
        false
    ));
    let running = "{\"total_count\":1,\"jobs\":[{\"status\":\"in_progress\"}]}";
    assert!(!immutable(
        d,
        "repos/o/r/actions/runs/1/attempts/3/jobs",
        running,
        false
    ));
    let all = "{\"total_count\":1,\"jobs\":[{\"status\":\"completed\"}]}";
    let jobs = "repos/o/r/actions/runs/1/attempts/3/jobs";
    assert!(!immutable(d, jobs, all, false));
    std::fs::write(
        d.join(format!(
            "imm-{}",
            key("repos/o/r/actions/runs/1/attempts/3")
        )),
        "x",
    )
    .unwrap();
    assert!(immutable(d, jobs, all, false));
}

#[test]
fn the_jobs_of_an_attempt_not_yet_stored_as_completed_are_not_stored_final() {
    let dir = tempfile::tempdir().unwrap();
    let jobs = "repos/o/r/actions/runs/7/attempts/2/jobs?per_page=100";
    let mut run = |_: &[&str]| {
        Ok(answer(
            "\"b\"",
            "",
            "{\"total_count\":1,\"jobs\":[{\"status\":\"completed\"}]}",
        ))
    };
    fetch(dir.path(), jobs, 1, &mut run).unwrap();
    assert!(!dir.path().join(format!("imm-{}", key(jobs))).exists());
}

#[test]
fn a_not_modified_answer_cannot_claim_a_full_first_page_is_the_last() {
    let dir = tempfile::tempdir().unwrap();
    let rows = (0..30).map(|n| n.to_string()).collect::<Vec<_>>().join(",");
    let body = format!("[{rows}]");
    let mut first = |_: &[&str]| Ok(answer("\"a\"", "", &body));
    assert!(
        !fetch(dir.path(), "repos/o/r/pulls", 1, &mut first)
            .unwrap()
            .more
    );
    let mut second = |_: &[&str]| Ok(out(1, NOT_MODIFIED, ""));
    assert!(
        fetch(dir.path(), "repos/o/r/pulls", 2, &mut second)
            .unwrap()
            .more
    );
}

#[test]
fn an_answer_without_headers_is_a_plain_body_and_is_not_stored() {
    let dir = tempfile::tempdir().unwrap();
    let mut run = |_: &[&str]| Ok(out(0, "[1]", ""));
    let reply = fetch(dir.path(), "repos/o/r/x", 1, &mut run).unwrap();
    assert_eq!((reply.body.as_str(), reply.more), ("[1]", false));
    assert!(!dir
        .path()
        .join(format!("etag-{}", key("repos/o/r/x")))
        .exists());
}

#[test]
fn the_cache_folder_differs_per_login_and_never_holds_the_token() {
    let one = scoped_dir(Some("secret-one")).unwrap();
    let two = scoped_dir(Some("secret-two")).unwrap();
    assert_ne!(one, two);
    assert_eq!(one, scoped_dir(Some("secret-one")).unwrap());
    assert!(!one.to_string_lossy().contains("secret"));
}

#[test]
fn a_graphql_limit_is_noted_for_graphql_only_and_keeps_the_stored_core_reset() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("limit.json"),
        "{\"core\":9000,\"graphql\":0}",
    )
    .unwrap();
    let mut run = |_: &[&str]| Ok(out(1, "", ""));
    let error = note_limit(dir.path(), 100, &mut run, true);
    assert!(error.contains("request limit used up"));
    assert!(blocked(dir.path(), 120, true).is_some());
    assert!(blocked(dir.path(), 120, false).is_some());
    assert!(blocked(dir.path(), 161, true).is_none());
    assert!(blocked(dir.path(), 161, false).is_some());
}

#[test]
fn a_graphql_errors_array_naming_the_limit_is_a_limit() {
    let limited: Value =
        serde_json::from_str("{\"errors\":[{\"type\":\"RATE_LIMITED\",\"message\":\"x\"}]}")
            .unwrap();
    let plain: Value = serde_json::from_str("{\"errors\":[{\"message\":\"not found\"}]}").unwrap();
    assert!(names_limit(&limited));
    assert!(!names_limit(&plain));
}

#[test]
fn a_refusal_for_the_limit_names_the_reset_and_blocks_later_calls_until_then() {
    let dir = tempfile::tempdir().unwrap();
    let mut run = |args: &[&str]| {
        Ok(if args.contains(&"rate_limit") {
            out(
                0,
                "{\"resources\":{\"core\":{\"remaining\":0,\"reset\":4000},\"graphql\":{\"remaining\":9,\"reset\":9}}}",
                "",
            )
        } else {
            out(
                1,
                "HTTP/2.0 403 Forbidden\r\n\r\n{\"message\":\"API rate limit exceeded\"}",
                "",
            )
        })
    };
    let error = fetch(dir.path(), "repos/o/r/x", 3000, &mut run).unwrap_err();
    assert_eq!(
        error,
        "GitHub request limit used up: no request is sent until 01:06:40Z (the reset time GitHub states), then reads resume"
    );
    assert_eq!(blocked(dir.path(), 3500, false), Some(error));
    assert_eq!(blocked(dir.path(), 3500, true), None);
    assert_eq!(blocked(dir.path(), 4000, false), None);
}

#[test]
fn a_limit_answer_that_cannot_be_read_waits_one_minute() {
    let dir = tempfile::tempdir().unwrap();
    let mut run = |args: &[&str]| {
        Ok(if args.contains(&"rate_limit") {
            out(1, "", "")
        } else {
            out(1, "", "HTTP 403: API rate limit exceeded")
        })
    };
    assert!(fetch(dir.path(), "repos/o/r/x", 100, &mut run).is_err());
    assert!(blocked(dir.path(), 159, false).is_some());
    assert!(blocked(dir.path(), 160, false).is_none());
}

#[test]
fn a_body_that_mentions_the_limit_is_still_an_answer() {
    let dir = tempfile::tempdir().unwrap();
    let mut run = |_: &[&str]| Ok(answer("\"a\"", "", "[\"API rate limit text\"]"));
    assert!(fetch(dir.path(), "repos/o/r/x", 1, &mut run).is_ok());
}
