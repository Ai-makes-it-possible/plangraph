//! The real command: which credential reaches `gh`, and what a broken token file leaves behind.
#![cfg(unix)]
use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const FROM_FILE: &str = "credential-of-the-file";
const FROM_ENVIRONMENT: &str = "credential-of-the-environment";
/// Logs its arguments and, by name, each credential variable that is set, then answers both
/// queries with empty pages.
const GH: &str = r#"#!/bin/sh
if [ -z "$GH_LOG" ]; then exit 0; fi
printf '%s\n' "$*" >> "$GH_LOG/arguments"
for name in GH_TOKEN GITHUB_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN; do
  if held=$(printenv "$name"); then echo "$name $held" >> "$GH_LOG/seen"; fi
done
empty='{"nodes":[],"pageInfo":{"hasNextPage":false,"endCursor":null}}'
case "$*" in
  *mergeQueue*) printf '{"data":{"repository":{"mergeQueue":{"entries":%s}}}}\n' "$empty" ;;
  *) printf '{"data":{"repository":{"pullRequests":%s}}}\n' "$empty" ;;
esac
"#;

fn run(home: &Path, token_file: Option<&Path>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .args(["pull-requests", "--json", "--out", "out.json"])
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("PATH", format!("{}:/usr/bin:/bin", home.display()))
        .env("GH_LOG", home)
        .env("PLANGRAPH_REPO", "owner/name");
    for name in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
    ] {
        command.env(name, FROM_ENVIRONMENT);
    }
    if let Some(file) = token_file {
        command.env("PLANGRAPH_GH_TOKEN_FILE", file);
    }
    command.output().unwrap()
}

fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join(".local/state/plangraph/runs")).unwrap();
    write_ready_script(home.path(), "gh", GH);
    home
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

#[test]
fn a_configured_token_file_is_the_only_credential_and_is_never_shown() {
    let home = home();
    let file = home.path().join("token.env");
    fs::write(&file, format!("GH_TOKEN={FROM_FILE}\n")).unwrap();
    let output = run(home.path(), Some(&file));
    assert!(output.status.success(), "{output:?}");
    let credentials = read(&home.path().join("seen"));
    // Both calls, the list and the queue, see these two variables and no other.
    let set = format!("GH_TOKEN {FROM_FILE}\nGH_ENTERPRISE_TOKEN {FROM_FILE}\n");
    assert_eq!(credentials, set.repeat(2));
    for shown in [
        read(&home.path().join("arguments")),
        read(&home.path().join("out.json")),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ] {
        assert!(!shown.contains(FROM_FILE), "{shown}");
    }
}

#[test]
fn an_unreadable_token_file_is_an_error_that_keeps_the_last_good_content() {
    let home = home();
    let empty = home.path().join("empty.env");
    fs::write(&empty, "# no token\n").unwrap();
    let good = json!({"schema":1,"last_good_at":"2026-12-01T00:00:00Z",
        "pull_requests":[{"number":7}]});
    // Set to nothing is as unreadable as a file that is not there.
    for file in [home.path().join("absent.env"), empty, "".into()] {
        fs::write(home.path().join("out.json"), good.to_string()).unwrap();
        let output = run(home.path(), Some(&file));
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let written: Value = serde_json::from_str(&read(&home.path().join("out.json"))).unwrap();
        assert_eq!(written["error"], "token file unreadable");
        assert_eq!(written["pull_requests"], good["pull_requests"]);
        assert_eq!(written["last_good_at"], good["last_good_at"]);
    }
    // No credential was borrowed to read the list anyway.
    assert!(!home.path().join("arguments").exists());
}

#[test]
fn without_a_token_file_the_environment_credential_is_used() {
    let home = home();
    let output = run(home.path(), None);
    assert!(output.status.success(), "{output:?}");
    let credentials = read(&home.path().join("seen"));
    let own = format!("GH_TOKEN {FROM_ENVIRONMENT}\n");
    assert!(credentials.starts_with(&own), "{credentials}");
}

/// Serves the three answers from files; like `gh`, it fails on an answer with `errors`.
const GH_PARTIAL: &str = r#"#!/bin/sh
if [ -z "$GH_LOG" ]; then exit 0; fi
case "$*" in
  *mergeQueue*) cat "$GH_LOG/queue.json" ;;
  *pullRequests*) cat "$GH_LOG/list.json" ;;
  *) cat "$GH_LOG/further.json"; exit 1 ;;
esac
"#;

#[test]
fn the_complete_heads_of_a_partly_failed_answer_of_gh_count() {
    let home = home();
    let path = home.path();
    write_ready_script(path, "gh", GH_PARTIAL);
    let page = |nodes: Value, next: bool| json!({"nodes":nodes,"pageInfo":{"hasNextPage":next,"endCursor":"100"}});
    let node = |number: u64| {
        let oid = format!("{number:040x}");
        json!({"number":number,"isDraft":false,"mergeable":"MERGEABLE","headRefOid":oid,
            "history":{"totalCount":0,"nodes":[]},
            "head":{"nodes":[{"commit":{"oid":oid,
                "statusCheckRollup":{"contexts":page(json!([]), true)}}}]}})
    };
    let failed = json!([{"__typename":"CheckRun","databaseId":1,"name":"last",
        "status":"COMPLETED","conclusion":"FAILURE"}]);
    let commit = json!({"statusCheckRollup":{"contexts":page(failed, false)}});
    for (name, answer) in [
        (
            "list",
            json!({"data":{"repository":{"pullRequests":
            page(json!([node(1), node(2)]), false)}}}),
        ),
        (
            "queue",
            json!({"data":{"repository":{"mergeQueue":{"entries":
            page(json!([]), false)}}}}),
        ),
        (
            "further",
            json!({"data":{"repository":{"c0":commit,"c1":commit}},
            "errors":[{"message":"x","path":["repository","c1","statusCheckRollup"]}]}),
        ),
    ] {
        fs::write(path.join(format!("{name}.json")), answer.to_string()).unwrap();
    }
    let output = run(path, None);
    assert!(output.status.success(), "{output:?}");
    let written: Value = serde_json::from_str(&read(&path.join("out.json"))).unwrap();
    let rows = &written["pull_requests"];
    assert_eq!(rows[0]["waits_for"], "check_failed", "{rows}");
    assert_eq!(rows[1]["waits_for"], "unknown", "{rows}");
    assert_eq!(rows[1]["detail"], "check runs", "{rows}");
}
