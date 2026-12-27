//! Exercise the real settings publication CLI and the authenticated forge adapter.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{fs, path::Path, process::Command};

const SOURCE: &str = "# preserve this comment\nbatch_max_items = 6 # keep\nopen_pr_bound = 20\n";
const LIST: &str = "repos/owner/repo/pulls?state=all&base=main&head=owner:codex/settings-1";
const HEAD: &str = "repos/owner/repo/git/ref/heads/main";
const BRANCHES: &str = "repos/owner/repo/git/matching-refs/heads/codex/settings-1";
const CONTENT: &str = "repos/owner/repo/contents/deploy/feeder/policy.toml";
const COMPARE: &str = "repos/owner/repo/compare/main...codex%2Fsettings-1";
const PULLS: &str = "repos/owner/repo/pulls";

/// Run the forge fixture with separate credentials for following and settings publication.
fn command(web: &Web, exchanges: &[(Vec<String>, Option<Value>)]) -> std::process::Output {
    let root = web.dir.path();
    fs::write(
        root.join("settings-token"),
        "GH_TOKEN=fixture-settings-token\n",
    )
    .unwrap();
    invoke(root, web.url(), Some("settings-token"), exchanges)
}

/// Serve ordered gh responses in a subprocess without touching the test runner's environment.
fn invoke(
    root: &Path,
    keeper_url: &str,
    settings_file: Option<&str>,
    exchanges: &[(Vec<String>, Option<Value>)],
) -> std::process::Output {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(root.join("forge-token"), "GH_TOKEN=fixture-read-token\n").unwrap();
    fs::write(root.join("call"), "0\n").unwrap();
    for (index, (args, response)) in exchanges.iter().enumerate() {
        fs::write(root.join(format!("args-{index}")), args.join("\n") + "\n").unwrap();
        fs::write(
            root.join(format!("response-{index}")),
            response.as_ref().map(Value::to_string).unwrap_or_default(),
        )
        .unwrap();
    }
    pg_worker_core::executable_test_support::write_script(
        &bin,
        "gh",
        r#"#!/bin/sh
set -eu
test "$1" = api
shift
index=$(cat "$HOME/call")
printf '%s\n' "$((index + 1))" >"$HOME/call"
test "$GH_TOKEN" = fixture-settings-token
printf '%s\n' "$@" >"$HOME/seen-$index"
cmp "$HOME/args-$index" "$HOME/seen-$index"
cat "$HOME/response-$index"
"#,
    );
    let mut cli = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    cli.args(["live-page", "publish-settings"])
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("HOME", root)
        .env("PG_URL", keeper_url)
        .env("PG_TOKEN_FILE", root.join("token"))
        .env("PLANGRAPH_WEB_SETTINGS_WRITE", "1")
        .env("PLANGRAPH_OUT", root.join("out"))
        .env("PLANGRAPH_LIVE_TREE", root.join("tree"))
        .env("PLANGRAPH_STATE", root.join("state.json"))
        .env("PLANGRAPH_REPO", "owner/repo")
        .env("PLANGRAPH_GH_TOKEN_FILE", root.join("forge-token"));
    if let Some(file) = settings_file {
        cli.env("PLANGRAPH_SETTINGS_TOKEN_FILE", root.join(file));
    }
    let output = cli.output().unwrap();
    assert_eq!(
        fs::read_to_string(root.join("call")).unwrap().trim(),
        exchanges.len().to_string(),
        "{output:?}"
    );
    for (index, (args, _)) in exchanges.iter().enumerate() {
        assert_eq!(
            fs::read_to_string(root.join(format!("seen-{index}"))).unwrap(),
            args.join("\n") + "\n",
            "{index}"
        );
    }
    output
}

/// Publisher opt-in with only the read token performs no forge calls and explains why.
#[test]
fn forge_publication_refuses_without_a_separate_settings_token() {
    let root = tempfile::tempdir().unwrap();
    for (file, reason) in [
        (None, "PLANGRAPH_SETTINGS_TOKEN_FILE is not set"),
        (
            Some("absent"),
            "PLANGRAPH_SETTINGS_TOKEN_FILE has no readable token",
        ),
        (
            Some("forge-token"),
            "the settings token matches the check-reading token",
        ),
    ] {
        let output = invoke(root.path(), "http://fixture.invalid", file, &[]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{output:?}"
        );
        assert!(!root.path().join("settings-forge.json").exists());
    }
}

/// Build the forge contents response with the bytes the repository actually contains.
fn contents(text: &str) -> Value {
    json!({"encoding":"base64","content":STANDARD.encode(text),"type":"file","sha":"original-blob"})
}

/// Return a proposal on the named repository, as GitHub does for forks too.
fn pull(repo: &str, number: u64) -> Value {
    json!({"number":number,"state":"open","html_url":format!("https://forge.example.invalid/owner/repo/pull/{number}"),
        "head":{"ref":"codex/settings-1","repo":{"full_name":repo}}})
}

/// Turn exact argument strings into one successful exchange.
fn exchange(args: &[&str], response: Value) -> (Vec<String>, Option<Value>) {
    (
        args.iter().map(|arg| (*arg).to_owned()).collect(),
        Some(response),
    )
}

/// The authenticated CLI submits one exact contents PUT, verifies its diff and ignores forks.
#[test]
fn forge_publication_commits_one_line_and_reuses_only_a_same_repository_pull() {
    let web = Web::new();
    assert_eq!(web.send(&edit(1, BATCH, json!(3), 0)).0, 200);
    let changed = SOURCE.replace(" = 6", " = 3");
    let branch_file = format!("{CONTENT}?ref=codex/settings-1");
    let base_file = format!("{CONTENT}?ref=base-commit");
    let foreign = pull("outsider/repo", 99);
    let own = pull("Owner/Repo", 7);
    let reply = command(&web, &[
        exchange(&[LIST], json!([foreign])),
        exchange(&[HEAD], json!({"object":{"sha":"base-commit"}})),
        exchange(&[&base_file], contents(SOURCE)),
        exchange(&[BRANCHES], json!([])),
        exchange(&["repos/owner/repo/git/refs","-X","POST","-f","ref=refs/heads/codex/settings-1","-f","sha=base-commit"], json!({})),
        exchange(&[&branch_file], contents(SOURCE)),
        exchange(&[CONTENT,"-X","PUT","-f","branch=codex/settings-1","-f","sha=original-blob","-f",
            &format!("content={}", STANDARD.encode(&changed)),"-f",
            "message=Change feeder setting\n\nKeeper settings event #1.\n\nWriter: plangraph settings publisher"], json!({})),
        exchange(&[COMPARE], json!({"merge_base_commit":{"sha":"base-commit"},
            "files":[{"filename":"deploy/feeder/policy.toml","status":"modified"}]})),
        exchange(&[&base_file], contents(SOURCE)),
        exchange(&[&branch_file], contents(&changed)),
        exchange(&[LIST], json!([foreign])),
        exchange(&[PULLS,"-X","POST","-f","base=main","-f","head=codex/settings-1","-f",
            "title=Change feeder setting batch_max_items","-f",
            "body=Settings request recorded by the owner service in Keeper event #1."], own.clone()),
    ]);
    assert!(reply.status.success(), "{reply:?}");
    let status: Value = serde_json::from_slice(&reply.stdout).unwrap();
    assert_eq!(status[BATCH]["link"], own["html_url"]);
    let repeat = command(&web, &[exchange(&[LIST], json!([foreign, own]))]);
    assert!(repeat.status.success(), "{repeat:?}");
    assert_eq!(reply.stdout, repeat.stdout);

    // A failed run that stops after the branch write must not open a PR for a different line.
    let wrong = changed.replace("open_pr_bound = 20", "open_pr_bound = 21");
    let rejected = command(
        &web,
        &[
            exchange(&[LIST], json!([foreign])),
            exchange(&[HEAD], json!({"object":{"sha":"base-commit"}})),
            exchange(&[&base_file], contents(SOURCE)),
            exchange(&[BRANCHES], json!([{"ref":"refs/heads/codex/settings-1"}])),
            exchange(&[&branch_file], contents(&wrong)),
            exchange(
                &[COMPARE],
                json!({"merge_base_commit":{"sha":"base-commit"},
            "files":[{"filename":"deploy/feeder/policy.toml","status":"modified"}]}),
            ),
            exchange(&[&base_file], contents(SOURCE)),
            exchange(&[&branch_file], contents(&wrong)),
        ],
    );
    assert!(!rejected.status.success());
    let status: Value = serde_json::from_slice(&rejected.stdout).unwrap();
    assert_eq!(
        status[BATCH]["reason"],
        "the settings branch has changes outside the requested line"
    );

    let missing = command(
        &web,
        &[
            exchange(&[LIST], json!([])),
            exchange(&[HEAD], json!({"object":{"sha":"base-commit"}})),
            exchange(&[&base_file], contents("open_pr_bound = 20\n")),
        ],
    );
    assert!(!missing.status.success());
    let status: Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(status[BATCH]["state"], "refused");

    assert_eq!(web.send(&edit(2, BATCH, Value::Null, 1)).0, 200);
    let closed = command(
        &web,
        &[
            exchange(&[LIST], json!([own])),
            exchange(
                &[
                    "repos/owner/repo/pulls/7",
                    "-X",
                    "PATCH",
                    "-f",
                    "state=closed",
                ],
                json!({}),
            ),
            exchange(&[BRANCHES], json!([{"ref":"refs/heads/codex/settings-1"}])),
            exchange(
                &[COMPARE],
                json!({"ahead_by":1,"merge_base_commit":{"sha":"base-commit"},
            "files":[{"filename":"deploy/feeder/policy.toml","status":"modified"}]}),
            ),
            exchange(&[&base_file], contents(SOURCE)),
            exchange(&[&branch_file], contents(&changed)),
            (
                vec![
                    "repos/owner/repo/git/refs/heads/codex/settings-1".into(),
                    "-X".into(),
                    "DELETE".into(),
                ],
                None,
            ),
        ],
    );
    assert!(closed.status.success(), "{closed:?}");
    let status: Value = serde_json::from_slice(&closed.stdout).unwrap();
    assert_eq!(status[BATCH], json!({"seq":2,"state":"undone"}));
}
