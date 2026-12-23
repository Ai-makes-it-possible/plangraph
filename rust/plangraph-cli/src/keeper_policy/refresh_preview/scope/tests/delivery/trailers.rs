//! Build fixture landings for authored, untagged and partial work.
mod manual;
pub(super) use manual::exercise_manual;
use std::{fs, path::Path};

/// Run fixture Git with an isolated identity and config.
pub(super) fn git(repo: &Path, args: &[&str]) {
    let output = pg_worker_core::git_test_support::command(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
}

/// Leave an older draft of the code delivery on a lane that never merged.
pub(super) fn leftover_lane(repo: &Path) {
    git(repo, &["checkout", "-qb", "lane/code-draft", ":/^base"]);
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/delivery.rs"), "draft\n").unwrap();
    git(repo, &["add", "src/delivery.rs"]);
    let output = pg_worker_core::git_test_support::command(repo)
        .args(["commit", "-qm", "draft the delivery"])
        .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00 +0000")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    git(repo, &["checkout", "-q", "main"]);
}

/// A merge envelope cannot attribute an untagged code commit to its named item.
pub(super) fn landings(repo: &Path) {
    let git = |args: &[&str]| git(repo, args);
    git(&["init", "-qb", "main"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    for (number, name, paths, trailers) in [
        (
            1,
            "spec",
            &[
                "docs/specs/design.md",
                "changelog.d/design.md",
                "docs-map.d/design.map",
            ][..],
            "Plan-Item: demo:SPEC\nPlan-Item: demo:REOPENED\nPlan-Item: demo:CODE",
        ),
        (
            2,
            "mixed",
            &["docs/specs/mixed.md"][..],
            "Plan-Item: demo:MIXED",
        ),
        (3, "code", &["src/delivery.rs"][..], "Plan-Item: demo:CODE"),
    ] {
        git(&["checkout", "-qb", name]);
        for path in paths {
            let path = repo.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "delivery\n").unwrap();
        }
        git(&["add", "."]);
        git(&["commit", "-qm", &format!("deliver {name}\n\n{trailers}")]);
        if name == "mixed" {
            fs::create_dir_all(repo.join("src")).unwrap();
            fs::write(repo.join("src/mixed.rs"), "// mixed delivery\n").unwrap();
            git(&["add", "src/mixed.rs"]);
            git(&["commit", "-qm", "implement the spec"]);
        }
        git(&["checkout", "-q", "main"]);
        git(&[
            "merge",
            "--no-ff",
            "-qm",
            &format!(
                "Merge pull request #{number} from fixture/{name}{}",
                if name == "mixed" {
                    "\n\nPlan-Item: demo:MIXED"
                } else {
                    ""
                }
            ),
            name,
        ]);
        git(&["branch", "-D", name]);
    }
}

/// Land thirteen independent keys in one PR and a refresh-only delivery in another.
pub(super) fn batch_landings(repo: &Path) -> (Vec<String>, Vec<String>) {
    let git = |args: &[&str]| git(repo, args);
    let spec_keys: Vec<_> = (1..=6).map(|i| format!("SPEC-{i}")).collect();
    let code_keys: Vec<_> = (1..=7).map(|i| format!("CODE-{i}")).collect();
    git(&["checkout", "-qb", "batch"]);
    for (directory, keys) in [("docs/specs", &spec_keys), ("src", &code_keys)] {
        for key in keys {
            let path = format!("{directory}/{key}.rs");
            fs::write(repo.join(&path), "delivery\n").unwrap();
            git(&["add", &path]);
            git(&[
                "commit",
                "-qm",
                &format!("deliver {key}\n\nPlan-Item: demo:{key}"),
            ]);
        }
    }
    git(&["checkout", "-q", "main"]);
    git(&[
        "merge",
        "--no-ff",
        "-qm",
        "Merge pull request #4 from fixture/batch",
        "batch",
    ]);
    git(&["checkout", "-qb", "refresh"]);
    fs::write(repo.join("docs/specs/refresh.md"), "specification\n").unwrap();
    git(&["add", "docs/specs/refresh.md"]);
    git(&[
        "commit",
        "-qm",
        "specify refresh\n\nPlan-Item: demo:REFRESH",
    ]);
    git(&["checkout", "-q", "main"]);
    fs::write(repo.join("src/upstream.rs"), "// upstream\n").unwrap();
    git(&["add", "src/upstream.rs"]);
    git(&["commit", "-qm", "upstream change"]);
    git(&["checkout", "-q", "refresh"]);
    git(&["merge", "--no-ff", "--no-commit", "main"]);
    fs::write(repo.join("src/upstream.rs"), "// merge resolution\n").unwrap();
    git(&["add", "src/upstream.rs"]);
    git(&[
        "commit",
        "-qm",
        "Merge main into refresh\n\nPlan-Item: demo:REFRESH",
    ]);
    git(&["checkout", "-q", "main"]);
    git(&[
        "merge",
        "--no-ff",
        "-qm",
        "Merge pull request #5 from fixture/refresh",
        "refresh",
    ]);
    (spec_keys, code_keys)
}

/// Put the item trailer on the plain merge itself, with code on its second parent.
pub(super) fn plain_landing(repo: &Path) {
    git(repo, &["checkout", "-qb", "plain"]);
    fs::write(repo.join("src/plain.rs"), "// plain delivery\n").unwrap();
    git(repo, &["add", "src/plain.rs"]);
    git(
        repo,
        &[
            "commit",
            "-qm",
            "implement plain delivery\n\nPlan-Item: PLAIN",
        ],
    );
    git(repo, &["checkout", "-q", "main"]);
    git(
        repo,
        &[
            "merge",
            "--no-ff",
            "-qm",
            "Merge branch 'plain'\n\nPlan-Item: PLAIN",
            "plain",
        ],
    );
}

#[derive(Clone, Copy)]
pub(super) enum Incident {
    Spec,
    OpenLane,
    Live,
}

impl Incident {
    /// Match the refusal from the same policy used for ordinary automatic closes.
    pub(super) fn reason(self) -> &'static str {
        match self {
            Self::Spec => "spec_only_landing",
            Self::OpenLane => "unmerged_work_or_lanes_unknown",
            Self::Live => "live_evidence_missing",
        }
    }
}

/// Build an incident witness while retaining the usual PR and branch topology.
pub(super) fn land_incident(repo: &Path, key: &str, incident: Incident) {
    let path = if matches!(incident, Incident::Spec) {
        "docs/specs/incident.md"
    } else {
        "src/incident.rs"
    };
    let file = repo.join(path);
    git(repo, &["checkout", "-qb", "incident"]);
    fs::write(&file, "landed work\n").unwrap();
    git(repo, &["add", path]);
    git(
        repo,
        &[
            "commit",
            "-qm",
            &format!("land incident witness\n\nPlan-Item: demo:{key}"),
        ],
    );
    git(repo, &["checkout", "-q", "main"]);
    git(
        repo,
        &[
            "merge",
            "--no-ff",
            "-qm",
            "Merge pull request #6 from fixture/incident",
            "incident",
        ],
    );
    if matches!(incident, Incident::OpenLane) {
        let branch = format!("lane/{}", key.to_ascii_lowercase());
        git(repo, &["checkout", "-qb", &branch]);
        fs::write(file, "fix pending in an open lane\n").unwrap();
        git(
            repo,
            &[
                "commit",
                "-qam",
                &format!("pending fix\n\nPlan-Item: demo:{key}"),
            ],
        );
        git(repo, &["checkout", "-q", "main"]);
    }
}

#[cfg(test)]
macro_rules! incident_test {
    ($name:ident, $key:literal, $kind:ident) => {
        /// Verify both preview and apply refuse the reported close shape.
        #[test]
        fn $name() {
            use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
            if let Some(py) = interpreter_for(module_path!(), stringify!($name)) {
                super::exercise(&py, Some(($key, Incident::$kind)), false);
            }
        }
    };
}

incident_test!(
    router_bin_inventory_has_no_code_delivery,
    "ROUTER-BIN-INVENTORY",
    Spec
);
incident_test!(
    routing_folder_readers_has_no_code_delivery,
    "ROUTING-FOLDER-READERS-REPOINT",
    Spec
);
incident_test!(
    disk_hygiene_fix_is_still_open,
    "DISK-HYGIENE-CLEANS-WITHOUT-PRIVILEGED-READER",
    OpenLane
);
incident_test!(
    ci_dispatch_requires_live_evidence,
    "CI-DISPATCH-ON-MAIN-COMPUTES-BASE",
    Live
);
incident_test!(
    batch_fast_checks_require_live_evidence,
    "LE-BATCH-FAST-CHECKS-STOP-AT-OPEN-PR-MERGED",
    Live
);
incident_test!(
    local_release_receipt_requires_live_evidence,
    "LOCAL-RELEASE-RECEIPT-READ-INSIDE-KEEPER",
    Live
);
incident_test!(
    merge_refresh_lock_requires_live_evidence,
    "LE-IN-KEEPER-MERGE-REFRESH-HOLDS-THE-LOCK-AND-GROWS-THE-HEAP",
    Live
);
incident_test!(
    merged_hint_requires_live_evidence,
    "LE-KEEPER-MERGED-HINT-TRAILER-ONLY",
    Live
);
