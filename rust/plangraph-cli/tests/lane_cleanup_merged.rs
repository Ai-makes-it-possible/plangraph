//! `plangraph lane-cleanup --merged-branches`: the remote branches of merged work, beside lanes.
#![cfg(unix)]

mod lane_support;
use lane_support::{git, Fixture};

/// The merged pull requests `gh pr list --state merged` serves, as (branch, head). A branch
/// written `fork:name` was merged from a fork's branch `name`.
fn set_merged(f: &Fixture, rows: &[(&str, &str)]) {
    let rows: Vec<String> = rows
        .iter()
        .map(|(head, sha)| {
            let (fork, head) = match head.strip_prefix("fork:") {
                Some(head) => (true, head),
                None => (false, *head),
            };
            format!(r#"{{"headRefName":"{head}","headRefOid":"{sha}","isCrossRepository":{fork}}}"#)
        })
        .collect();
    f.set("merged.json", &format!("[{}]", rows.join(",")));
}

fn branches(f: &Fixture) -> Vec<String> {
    let bare = f.work.parent().unwrap().join("fixture/origin.git");
    git(
        &bare,
        &["for-each-ref", "--format=%(refname:strip=2)", "refs/heads"],
    )
    .lines()
    .map(String::from)
    .collect()
}

/// Two branches of merged work and five that must stay.
fn fixture() -> (Fixture, String, String) {
    let f = Fixture::new();
    let done = f.lane("codex/done", "main", "d.txt", "d\n");
    f.main_ff("codex/done");
    let squash = f.lane("codex/squash", "main", "s.txt", "s\n");
    f.main_pick(&squash);
    // At the tip of main with no pull request of this repository: a branch somebody has just
    // started. A fork merged a branch of the same name at the same commit.
    git(
        &f.work,
        &["push", "-q", "origin", "main:refs/heads/codex/fresh"],
    );
    // Its pull request merged an earlier head; this commit is nowhere else.
    let early = f.lane("codex/moved", "main", "e.txt", "e\n");
    f.main_ff("codex/moved");
    f.lane("codex/moved", "codex/moved", "later.txt", "later\n");
    let base = f.lane("codex/base", "main", "b.txt", "b\n");
    f.main_ff("codex/base");
    let release = f.lane("release/1", "main", "r.txt", "r\n");
    f.main_ff("release/1");
    // `codex/fresh` stands where main stood when it was pushed.
    let bare = f.work.parent().unwrap().join("fixture/origin.git");
    let tip = git(&bare, &["rev-parse", "refs/heads/codex/fresh"])
        .trim()
        .to_owned();
    set_merged(
        &f,
        &[
            ("codex/done", &done),
            ("codex/squash", &squash),
            ("codex/moved", &early),
            ("codex/base", &base),
            ("release/1", &release),
            ("fork:codex/fresh", &tip),
        ],
    );
    f.set_pulls(&[(7, "codex/stacked", "codex/base", &base)]);
    (f, done, squash)
}

const ALL: [&str; 7] = [
    "codex/base",
    "codex/done",
    "codex/fresh",
    "codex/moved",
    "codex/squash",
    "main",
    "release/1",
];

#[test]
fn merged_work_branches_are_a_dry_run_until_applied() {
    let (f, done, squash) = fixture();
    let (code, text) = f.cleanup(&[]);
    assert_eq!(code, 0, "{text}");
    // These are young and no history names them, so the default offers none.
    assert!(!text.contains("would-delete"), "{text}");

    let (code, text) = f.cleanup(&["--merged-branches"]);
    assert_eq!(code, 0, "{text}");
    for name in ["codex/done", "codex/squash"] {
        let line = text
            .lines()
            .find(|l| l.contains(&format!("refs/heads/{name} ")))
            .unwrap_or_else(|| panic!("{name}: {text}"));
        assert!(line.contains(" would-delete ("), "{line}");
    }
    assert_eq!(text.matches("would-delete").count(), 2, "{text}");
    assert_eq!(branches(&f), ALL, "{text}");
    assert_eq!(f.restore_text(), "");

    git(
        &f.work,
        &["config", "remote.origin.plangraph-lane-delete", "app"],
    );
    let (code, text) = f.cleanup(&["--merged-branches", "--apply"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(
        branches(&f),
        [
            "codex/base",
            "codex/fresh",
            "codex/moved",
            "main",
            "release/1"
        ],
        "{text}"
    );
    let restore = f.restore_text();
    for sha in [&done, &squash] {
        assert!(restore.contains(sha.as_str()), "{restore}");
        git(
            &f.work,
            &[
                "rev-parse",
                "--verify",
                &format!("refs/plangraph/restore/{sha}"),
            ],
        );
    }
}

#[test]
fn a_merged_branch_goes_only_through_the_marked_remote_and_the_gate() {
    let (f, _, _) = fixture();
    let (code, text) = f.cleanup(&["--merged-branches", "--apply"]);
    assert_eq!(code, 3, "{text}");
    assert_eq!(branches(&f), ALL, "{text}");
    assert!(
        text.contains("is not marked plangraph-lane-delete=app"),
        "{text}"
    );

    f.hook_on(true);
    let (code, text) = f.cleanup(&["--merged-branches", "--apply"]);
    assert_eq!(code, 0, "{text}");
    assert!(!branches(&f).contains(&"codex/done".to_owned()), "{text}");
    assert_eq!(branches(&f).len(), ALL.len() - 2, "{text}");
}

/// The names and evidence branches the default keeps stay kept under the flag.
#[test]
fn the_flag_keeps_site_protected_and_evidence_branches() {
    let f = Fixture::new();
    let kept = f.lane("codex/kept", "main", "k.txt", "k\n");
    f.main_ff("codex/kept");
    let proof = f.lane("ci-evidence/run", "main", "p.txt", "p\n");
    f.main_ff("ci-evidence/run");
    set_merged(&f, &[("codex/kept", &kept), ("ci-evidence/run", &proof)]);
    f.site_config("[lane_cleanup]\nprotected_branches = [\"codex/kept\"]\n");
    let (code, text) = f.cleanup(&["--merged-branches"]);
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("would-delete"), "{text}");
}
