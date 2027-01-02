//! A landing delivers an item only when its proof file covers every done point.
use super::{harness::Harness, json, trailers::git, Python};
use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_with;
use serde_json::Value;
use std::{fs, path::Path};

const DONE: &str = "the first point holds; the second point holds";

/// The proof file of one item; `covered` points are written, the rest are left out.
fn proofs(key: &str, covered: usize) -> String {
    let mut text = format!("item = \"demo:{key}\"\n");
    for point in ["the first point holds", "the second point holds"]
        .iter()
        .take(covered)
    {
        text.push_str(&format!(
            "[[point]]\ntext = \"{point}\"\nstate = \"proved\"\nproof = \"src/{}.rs::holds\"\n",
            key.to_lowercase()
        ));
    }
    text
}

/// Merge a pull request that delivers `key` with `covered` points proved.
fn deliver(repo: &Path, number: u32, key: &str, covered: usize) {
    let branch = key.to_lowercase();
    git(repo, &["checkout", "-qb", &branch]);
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join(format!("src/{branch}.rs")), "fn holds() {}\n").unwrap();
    fs::create_dir_all(repo.join("done.d/demo")).unwrap();
    fs::write(
        repo.join(format!("done.d/demo/{key}.toml")),
        proofs(key, covered),
    )
    .unwrap();
    git(repo, &["add", "."]);
    git(
        repo,
        &[
            "commit",
            "-qm",
            &format!("deliver {key}\n\nPlan-Item: demo:{key}"),
        ],
    );
    git(repo, &["checkout", "-q", "main"]);
    git(
        repo,
        &[
            "merge",
            "--no-ff",
            "-qm",
            &format!("Merge pull request #{number} from fixture/{branch}"),
            &branch,
        ],
    );
}

/// An open lane item whose done text names two points.
fn item(key: &str) -> Value {
    json!({
        "key":format!("demo:{key}"), "project":"demo", "state":"open", "epoch":1,
        "kind":"lane", "review_tier":"none", "note":"no deploy needed: fixture",
        "done_criteria":DONE
    })
}

#[test]
fn an_unproved_point_keeps_the_item_open_and_a_complete_item_closes() {
    let Some(py) = interpreter_with(
        module_path!(),
        "an_unproved_point_keeps_the_item_open_and_a_complete_item_closes",
        |child| {
            let policy = crate::test_python::cargo_binary("plangraph")
                .expect("build the checkout's plangraph binary for the Keeper proof fixture");
            child.env("PG_KEEPER_POLICY_BIN", std::path::absolute(policy).unwrap());
        },
    ) else {
        return;
    };
    exercise(&py);
}

fn exercise(py: &Python) {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path();
    git(repo, &["init", "-qb", "main"]);
    git(repo, &["commit", "--allow-empty", "-qm", "base"]);
    // A merge before the proof folder was adopted closes as before.
    deliver_unadopted(repo, 1, "OLD");
    fs::create_dir_all(repo.join("done.d")).unwrap();
    fs::write(repo.join("done.d/README.md"), "proof files\n").unwrap();
    git(repo, &["add", "done.d"]);
    git(repo, &["commit", "-qm", "adopt the proof folder"]);
    deliver(repo, 2, "WHOLE", 2);
    deliver(repo, 3, "HALF", 1);
    let repos = json!({"demo": {"path":repo}});
    let harness = Harness::new(py, repo, &repos, false);

    let report = harness.pass(&[item("OLD")], false);
    assert_eq!(report["would_close"][0]["key"], "demo:OLD", "{report}");

    let report = harness.pass(&[item("WHOLE")], false);
    assert_eq!(report["would_close"][0]["key"], "demo:WHOLE", "{report}");

    let report = harness.pass(&[item("HALF")], false);
    assert_eq!(report["would_close"], json!([]), "{report}");
    let reason = report["listed"][0]["reason"].as_str().unwrap();
    assert!(
        reason.contains("done_points_unproved") && reason.contains("the second point holds"),
        "{report}"
    );
    assert!(!reason.contains("the first point holds"), "{report}");

    // Once the facts are kept, a close that finds no repository still answers from them.
    let report = harness.pass_after(&[item("WHOLE")], false, || {
        fs::rename(repo.join(".git"), repo.join(".git-away")).unwrap();
    });
    assert_eq!(report["would_close"][0]["key"], "demo:WHOLE", "{report}");
    fs::rename(repo.join(".git-away"), repo.join(".git")).unwrap();
}

/// Merge a pull request that delivers `key` without any proof file, before the folder exists.
fn deliver_unadopted(repo: &Path, number: u32, key: &str) {
    let branch = key.to_lowercase();
    git(repo, &["checkout", "-qb", &branch]);
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join(format!("src/{branch}.rs")), "fn holds() {}\n").unwrap();
    git(repo, &["add", "."]);
    git(
        repo,
        &[
            "commit",
            "-qm",
            &format!("deliver {key}\n\nPlan-Item: demo:{key}"),
        ],
    );
    git(repo, &["checkout", "-q", "main"]);
    git(
        repo,
        &[
            "merge",
            "--no-ff",
            "-qm",
            &format!("Merge pull request #{number} from fixture/{branch}"),
            &branch,
        ],
    );
}
