use pg_worker_core::host_command::{capture, output};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command, time::Duration};

const LIMIT: Duration = Duration::from_secs(15);

/// Issue a live-page CLI operation with an isolated deployment configuration.
fn cli(root: &Path, args: &[&str]) -> std::process::Output {
    capture(
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .arg("live-page")
            .args(args)
            .env("PLANGRAPH_LIVE_TREE", root.join("live tree"))
            .env("PLANGRAPH_OUT", root.join("served pages"))
            .env("PLANGRAPH_STATE", root.join("state/ledger.json"))
            .env("PLANGRAPH_REPO", "owner/repo")
            .env("PLANGRAPH_GH_TOKEN_FILE", root.join("github-token"))
            .env_remove("PLANGRAPH_ALERT_CMD")
            .env_remove("PG_TOKEN_FILE"),
        LIMIT,
    )
    .unwrap()
}

/// Run fixture Git with a bounded command and an explicit repository.
fn git(root: &Path, args: &[&str]) -> String {
    String::from_utf8(
        output(
            Command::new("git")
                .arg("-C")
                .arg(root.join("live tree"))
                .args(args)
                .env("GIT_AUTHOR_NAME", "Fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
                .env("GIT_COMMITTER_NAME", "Fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid"),
            LIMIT,
        )
        .unwrap(),
    )
    .unwrap()
    .trim()
    .to_owned()
}

/// Parse the command's one-line machine-readable response.
fn only_json_line(bytes: &[u8]) -> Value {
    let text = std::str::from_utf8(bytes).unwrap();
    assert_eq!(text.lines().count(), 1);
    serde_json::from_str(text).unwrap()
}

/// Exercise CLI stdout, exit status and the verified commit handoff with real Git.
#[test]
fn live_page_cli_keeps_one_line_protocol_and_verified_handoff() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let root = scratch.path();
    let tree = root.join("live tree");
    let out = root.join("served pages");
    fs::create_dir(&tree).unwrap();
    fs::create_dir(&out).unwrap();
    git(root, &["init", "--quiet"]);
    fs::write(tree.join("file"), "committed content").unwrap();
    git(root, &["add", "file"]);
    git(
        root,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ],
    );
    let head = git(root, &["rev-parse", "HEAD"]);
    let unchecked = cli(root, &["export"]);
    assert_eq!(unchecked.status.code(), Some(3));
    assert!(unchecked.stdout.is_empty());
    assert_eq!(only_json_line(&unchecked.stderr)["status"], "unverified");

    let follow = cli(root, &["follow"]);
    assert!(follow.status.success());
    assert_eq!(
        only_json_line(&follow.stdout),
        json!({"action":"kept","reason":"no_token","sha":null})
    );

    fs::write(
        root.join("state/ledger.json"),
        json!({"green_sha":head,"green_since":100}).to_string(),
    )
    .unwrap();
    let exported = cli(root, &["export"]);
    assert!(exported.status.success());
    assert_eq!(
        String::from_utf8(exported.stdout).unwrap(),
        format!("{}\n", &head[..10])
    );
    assert_eq!(
        fs::read_to_string(root.join("state/render-tree/file")).unwrap(),
        "committed content"
    );

    fs::write(
        out.join("plan-cdn.html"),
        format!(r#"<meta name="plangraph-build" content="{}">"#, &head[..10]),
    )
    .unwrap();
    let check = cli(root, &["check"]);
    assert!(check.status.success());
    assert_eq!(only_json_line(&check.stdout)["status"], "ok");
}

/// A configuration refusal reports the environment name and exits with status 2.
#[test]
fn live_page_cli_refuses_bad_configuration_with_no_stdout() {
    let result = capture(
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["live-page", "follow"])
            .env_clear(),
        LIMIT,
    )
    .unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
    assert_eq!(
        String::from_utf8(result.stderr).unwrap().trim(),
        "live-page: PLANGRAPH_OUT is not set"
    );
}

/// No handler still produces a journal alert, and state errors keep the JSON contract.
#[test]
fn live_page_cli_reports_state_errors_and_stderr_alerts() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let root = scratch.path();
    fs::create_dir(root.join("state")).unwrap();
    fs::write(
        root.join("state/ledger.json"),
        json!({"green_sha":"1111111111111111111111111111111111111111","green_since":1}).to_string(),
    )
    .unwrap();
    let check = cli(root, &["check"]);
    assert!(check.status.success());
    assert_eq!(only_json_line(&check.stdout)["status"], "alerted");
    assert!(String::from_utf8(check.stderr)
        .unwrap()
        .starts_with("plangraph page stale:"));
    fs::remove_file(root.join("state/ledger.json.plangraph-lock")).unwrap();
    fs::create_dir(root.join("state/ledger.json.plangraph-lock")).unwrap();
    for (verb, key) in [("follow", "reason"), ("check", "status")] {
        let failed = cli(root, &[verb]);
        assert!(failed.status.success());
        assert_eq!(only_json_line(&failed.stdout)[key], "error");
        assert!(String::from_utf8(failed.stderr)
            .unwrap()
            .contains("state operation failed"));
    }
}
