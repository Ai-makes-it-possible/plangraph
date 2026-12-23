//! `plangraph review` accepts a split answer only when the supervisor lists every seat.
#![cfg(unix)]
mod review_support;

use pg_worker_core::{
    executable_test_support::write_private_executable,
    review_split::{ReviewManifest, ReviewPart},
};
use review_support::{git, init_repo_with_origin, plangraph_bin, repo_root};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command, process::Output};

/// A joined answer with every scope passed by one family.
fn answer(base: &str, head: &str) -> Value {
    let manifest = ReviewManifest {
        criteria_digest: String::new(),
        base: base.into(),
        head: head.into(),
        parts: [None, Some("integration".to_owned())]
            .into_iter()
            .enumerate()
            .map(|(index, name)| ReviewPart {
                name,
                dependency_digest: String::new(),
                paths: vec![format!("{index}.rs")],
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: format!("patch-{index}"),
            })
            .collect(),
    };
    let seats: Vec<_> = (0..2)
        .map(|index| {
            json!({"run_id":format!("run-{:032x}", index + 1),"role":"review","status":"completed",
                "exit_code":0,"head_sha":head,"served_family":"muse","served_model":"fixture",
                "witness_kind":"response-side-gateway-call-log",
                "chosen_leg":{"id":"opencode-go-muse-ember","family":"muse"},
                "review_group":{"index":index+1,"head":head,"manifest_digest":manifest.digest(),
                    "patch_digest":manifest.parts[index].digest},
                "stdout_tail":format!("HEAD: {head}\nFILES READ: 0.rs\nTEST-GAMING: no\nVERDICT: PASS\n")})
        })
        .collect();
    json!({"manifest":manifest,"manifest_digest":manifest.digest(),"seats":seats,
        "verdict":"PASS","join_protocol":2})
}

/// Run the command against a supervisor that returns exactly this answer.
fn review(root: &Path, work: &Path, range: (&str, &str), reply: &Value) -> (Output, bool) {
    let bin = root.join("bin");
    fs::create_dir_all(bin.join("config/plangraph")).unwrap();
    fs::write(
        bin.join("config/plangraph/reliability.json"),
        r#"{"review_parts":{"max_changed_lines":1}}"#,
    )
    .unwrap();
    let reply_path = root.join("reply.json");
    fs::write(&reply_path, reply.to_string()).unwrap();
    write_private_executable(
        bin.join("pg-spawnd"),
        "#!/bin/sh\ncat >\"$SPLIT_REPLY.request\"\ncat \"$SPLIT_REPLY\"\n",
    );
    let path = std::env::join_paths(
        std::iter::once(bin.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let approval = root.join("approval.txt");
    let _ = fs::remove_file(&approval);
    let output = Command::new(plangraph_bin())
        .args(["review", "--base", range.0, "--head", range.1, "--no-fetch"])
        .arg("--repo")
        .arg(work)
        .arg("--approval")
        .arg(&approval)
        .env("PATH", path)
        .env("XDG_CONFIG_HOME", bin.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("PYTHONPATH", repo_root().join("src"))
        .env("SPLIT_REPLY", &reply_path)
        .output()
        .unwrap();
    let approved = approval.exists();
    (output, approved)
}

#[test]
fn a_split_answer_with_an_open_seat_or_an_old_protocol_is_no_approval() {
    let (tmp, work, _bare, base) = init_repo_with_origin();
    git(&work, &["checkout", "-b", "feat"]);
    for name in ["0.rs", "1.rs"] {
        fs::write(work.join(name), "pub fn fixture() {}\n").unwrap();
    }
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-m", "change\n\nWriter: gemini run-1"]);
    let head = git(&work, &["rev-parse", "HEAD"]);
    let range = (base.as_str(), head.as_str());
    let full = answer(&base, &head);

    let mut old = full.clone();
    old.as_object_mut().unwrap().remove("join_protocol");
    let (output, approved) = review(tmp.path(), &work, range, &old);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!approved && !output.status.success(), "{stderr}");
    assert!(stderr.contains("join protocol 1"), "{stderr}");

    let mut open = full.clone();
    let seats = open["seats"].as_array_mut().unwrap();
    seats.push(json!({"status":"queued","admitting":"opencode-go-subq-savant"}));
    let (output, approved) = review(tmp.path(), &work, range, &open);
    assert!(!approved && !output.status.success(), "{output:?}");

    let (output, approved) = review(tmp.path(), &work, range, &full);
    assert!(approved && output.status.success(), "{output:?}");
    let sent: Value =
        serde_json::from_slice(&fs::read(tmp.path().join("reply.json.request")).unwrap()).unwrap();
    assert_eq!(sent["join_protocol"], 2, "{sent}");
}
