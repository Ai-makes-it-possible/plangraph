//! `plangraph lane-cleanup` over every branch: each rule with one branch kept and one deleted.
#![cfg(unix)]

mod lane_support;
use lane_support::{git, Fixture};

fn has(f: &Fixture, name: &str) -> bool {
    f.branches().iter().any(|branch| branch == name)
}

fn line<'a>(text: &'a str, name: &str) -> &'a str {
    let start = format!("branch refs/heads/{name} ");
    text.lines()
        .find(|line| line.starts_with(&start))
        .unwrap_or_else(|| panic!("no line for {name}\n{text}"))
}

/// Protected names, evidence branches, finished and unfinished work.
fn mixed() -> Fixture {
    let f = Fixture::new();
    let names = [
        "done",
        "alpha",
        "beta",
        "gh-readonly-queue/main/pr-1",
        "release/1",
        "ci-evidence/run",
        "land-proof/run",
    ];
    for (i, name) in names.iter().enumerate() {
        f.aged(name, "main", &format!("f{i}.txt"));
    }
    f.merge_into_main(&names);
    let squashed = f.aged("topic/squashed", "main", "s.txt");
    f.set_history("topic/squashed", &[(4, "MERGED", "main", &squashed, false)]);
    f.aged("topic/wip", "main", "w.txt");
    f.site_config("[lane_cleanup]\nprotected_branches = [\"release/**\"]\n");
    f.hook_on(true);
    f
}

#[test]
fn the_dry_run_reports_every_branch_and_deletes_nothing() {
    let f = mixed();
    let before = f.branches();
    let (code, text) = f.cleanup(&[]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(f.branches(), before, "{text}");
    for name in &before {
        line(&text, name);
    }
    assert!(line(&text, "done").contains("merged would-delete (tip is inside main)"));
    assert!(line(&text, "topic/squashed").contains("pull request #4 merged"));
    assert!(
        text.contains("classes evidence=2 merged=1 pr-merged=1 protected=5 unmerged=1"),
        "{text}"
    );
    assert!(f.restore_text().is_empty());
}

#[test]
fn protected_and_evidence_names_stay_while_finished_branches_go() {
    let f = mixed();
    let tip = git(&f.work, &["rev-parse", "done"]);
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 0, "{text}");
    assert!(!has(&f, "done") && !has(&f, "topic/squashed"), "{text}");
    for name in [
        "main",
        "alpha",
        "beta",
        "gh-readonly-queue/main/pr-1",
        "release/1",
    ] {
        assert!(has(&f, name), "{name}\n{text}");
        assert!(line(&text, name).contains("protected-name"), "{text}");
    }
    for name in ["ci-evidence/run", "land-proof/run"] {
        assert!(has(&f, name), "{name}\n{text}");
        assert!(line(&text, name).contains("evidence branch"), "{text}");
    }
    assert!(has(&f, "topic/wip"));
    assert!(line(&text, "topic/wip").contains("unmerged kept (no pull request into main"));
    // The pinned commit restores a deleted branch.
    let restore = f.restore_text();
    let row = restore
        .lines()
        .find(|row| row.contains("refs/heads/done"))
        .expect(&restore);
    assert_eq!(row.split('\t').nth(3), Some(tip.as_str()));
    let pin = format!("refs/plangraph/restore/{tip}");
    assert_eq!(git(&f.work, &["rev-parse", "--verify", &pin]), tip);
}

#[test]
fn pull_requests_claims_checkouts_and_age_decide() {
    let f = Fixture::new();
    let names = [
        "pr-head",
        "pr-base",
        "claimed",
        "held",
        "checked-out",
        "free",
    ];
    for (i, name) in names.iter().enumerate() {
        f.aged(name, "main", &format!("f{i}.txt"));
    }
    f.merge_into_main(&names);
    f.lane("fresh", "main", "fresh.txt", "x\n");
    let pushed = f.lane("fresh-pr", "main", "fresh-pr.txt", "x\n");
    f.lane("reused", "main", "reused.txt", "x\n");
    f.lane("lane/fresh", "main", "lane.txt", "x\n");
    f.merge_into_main(&["fresh", "fresh-pr", "reused", "lane/fresh"]);
    let elsewhere = "3".repeat(40);
    f.set_history(
        "reused",
        &[
            (6, "CLOSED", "main", &elsewhere, false),
            (7, "MERGED", "main", &elsewhere, false),
        ],
    );
    f.set_history("fresh-pr", &[(1, "MERGED", "main", &pushed, false)]);
    let old = f.aged("moved-on", "main", "mo.txt");
    f.lane("moved-on", "moved-on", "mo2.txt", "more\n");
    f.set_history("moved-on", &[(2, "MERGED", "main", &old, false)]);
    let stacked = f.aged("stacked", "main", "st.txt");
    f.set_history("stacked", &[(3, "MERGED", "integration", &stacked, false)]);
    let forked = f.aged("forked", "main", "fo.txt");
    f.set_history("forked", &[(5, "MERGED", "main", &forked, true)]);
    f.set_pulls(&[
        (8, "pr-head", "main", &"1".repeat(40)),
        (9, "other", "pr-base", &"2".repeat(40)),
    ]);
    f.set("claims.json", r#"{"paths":[],"branches":["claimed"]}"#);
    std::fs::create_dir_all(&f.state).unwrap();
    std::fs::write(f.state.join("lane-holds.txt"), "refs/heads/held\n").unwrap();
    git(&f.work, &["checkout", "-q", "checked-out"]);
    f.hook_on(true);
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 0, "{text}");
    for (name, why) in [
        ("pr-head", "open-pr-head"),
        ("pr-base", "open-pr-base"),
        ("claimed", "(claimed)"),
        ("held", "held-for-settlement"),
        ("checked-out", "checked-out"),
        ("fresh", "younger than 72 hours"),
        ("reused", "younger than 72 hours"),
        ("moved-on", "no pull request into main merged at this tip"),
        ("stacked", "no pull request into main merged at this tip"),
        ("forked", "unmerged kept (no pull request into main"),
    ] {
        assert!(has(&f, name), "{name} deleted\n{text}");
        assert!(line(&text, name).contains(why), "{name}: {text}");
    }
    let reads = std::fs::read_to_string(f.gh.join("history-reads")).unwrap();
    assert_eq!(reads, "read\n", "one history read per run\n{text}");
    // The controls: no protection, a young branch with a merged pull request, a young merged lane.
    for name in ["free", "fresh-pr", "lane/fresh"] {
        assert!(!has(&f, name), "{name} kept\n{text}");
    }
}

#[test]
fn a_branch_that_moves_before_the_push_stays() {
    let f = Fixture::new();
    f.aged("raced", "main", "r.txt");
    f.aged("steady", "main", "s.txt");
    f.merge_into_main(&["raced", "steady"]);
    let other = f.aged("other", "main", "o.txt");
    let bare = f.work.parent().unwrap().join("fixture/origin.git");
    // The fresh open-PR read sits between the door's tip check and its push.
    f.set(
        "on-head-raced",
        &format!(
            "/usr/bin/git -C '{}' update-ref refs/heads/raced {other}\n",
            bare.display()
        ),
    );
    git(
        &f.work,
        &["config", "remote.origin.plangraph-lane-delete", "app"],
    );
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 0, "{text}");
    assert!(has(&f, "raced") && !has(&f, "steady"), "{text}");
    assert!(
        line(&text, "raced").contains(&format!("moved-to {other}")),
        "{text}"
    );
}

#[test]
fn no_answer_keeps_and_the_limit_leaves_the_rest_for_the_next_run() {
    let f = Fixture::new();
    f.aged("a", "main", "a.txt");
    f.aged("b", "main", "b.txt");
    f.merge_into_main(&["a", "b"]);
    f.aged("doubt", "main", "d.txt");
    f.set("history-doubt.json", "gateway timeout");
    f.site_config("[lane_cleanup]\nmax_deletes = 1\n");
    f.hook_on(true);
    let run = f
        .cleanup_command(&["--apply"])
        .env("PLANGRAPH_HOST_NAME", "near")
        .output()
        .unwrap();
    let code = run.status.code().unwrap();
    let text = String::from_utf8_lossy(&run.stdout);
    assert_eq!(code, 0, "{text}");
    assert!(!has(&f, "a") && has(&f, "b") && has(&f, "doubt"), "{text}");
    assert!(
        line(&text, "doubt").contains("history unavailable"),
        "{text}"
    );
    assert!(line(&text, "b").contains("per-run delete limit"), "{text}");
    assert!(text.contains("deferred=1"), "{text}");
    let receipt: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            f.root
                .path()
                .join(pg_worker_core::settings_receipt::CLEANUP_RECEIPT),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(receipt["host"], "near");
    assert_eq!(receipt["file"], "examples/site.toml.example");
    assert_eq!(
        receipt["values"][0],
        serde_json::json!({
            "key":["lane_cleanup","max_deletes"],"value":"1"
        })
    );
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 0, "{text}");
    assert!(!has(&f, "b") && has(&f, "doubt"), "{text}");
}

#[test]
fn the_delete_gate_allows_only_what_the_door_prepared() {
    let f = Fixture::new();
    let sha = f.lane("topic/x", "main", "x.txt", "x\n");
    f.hook_on(true);
    let record = f.root.path().join("record.tsv");
    let rows: String = ["topic/x", "main", "ci-evidence/x", "release/x"]
        .iter()
        .map(|name| format!("repo\t-\trefs/heads/{name}\t{sha}\t\n"))
        .collect();
    std::fs::write(&record, rows).unwrap();
    let gate = |remote: &str, name: &str, sha: &str, record_named: bool| {
        let reference = format!("refs/heads/{name}");
        let mut command = f.command(&["lane-cleanup", "delete-gate", remote, &reference, sha]);
        command.current_dir(&f.work);
        if record_named {
            command.env("PLANGRAPH_LANE_DELETE_RECORD", &record);
        }
        command.output().unwrap()
    };
    let refused = |name: &str, why: &str| {
        let out = gate("origin", name, &sha, true);
        let text = String::from_utf8_lossy(&out.stderr).to_string();
        assert_eq!(out.status.code(), Some(0), "{name}: {text}");
        assert_eq!(out.stdout, b"false\n", "{name}: {text}");
        assert!(text.contains(why), "{name}: {text}");
    };
    refused("topic/x", "not pinned");
    git(
        &f.work,
        &["update-ref", &format!("refs/plangraph/restore/{sha}"), &sha],
    );
    let allowed = gate("origin", "topic/x", &sha, true);
    assert!(allowed.status.success() && allowed.stdout == b"true\n");
    f.site_config("[lane_cleanup]\nprotected_branches = [\"release/x\"]\n");
    refused("release/x", "protected by the site config");
    refused("main", "not a deletable branch");
    refused("ci-evidence/x", "not a deletable branch");
    refused("topic/unrecorded", "does not hold this ref");
    let unmarked = gate("elsewhere", "topic/x", &sha, true);
    assert_eq!(unmarked.stdout, b"false\n");
    let plain = gate("origin", "topic/x", &sha, false);
    assert!(plain.status.success());
    assert!(plain.stderr.is_empty() && plain.stdout == b"false\n");
}
