//! A rerun of `land-train finish` continues where the last run stopped.
use super::*;

const BRANCH: &str = "land/d7171-go-1347";
const KEY_A: &str = "plangraph:CI-WAIT-RETURNS-WHEN-CI-ENDS";
const KEY_B: &str = "plangraph:B";

#[path = "finish_log_tests.rs"]
mod log_tests;

/// A merged PR needs positive ancestry evidence before any settlement takes place.
#[test]
fn finish_refuses_merge_outside_main_before_settlement() {
    let fx = fixture();
    let mut host = Fake::new();
    for status in ["behind", "diverged", ""] {
        host.merge_status = status;
        let error = finish(&args(&fx, true), &mut host).unwrap_err();
        assert!(error.contains("merge not verified on main"), "{error}");
        for effect in ["go-row", "POST", "PUT", "evidence", "merge-close"] {
            assert!(!host.called(&[effect]), "{effect}");
        }
    }
    host.merge_status = "identical";
    assert!(finish(&args(&fx, false), &mut host).is_ok());
    host.merge_status = "ahead";
    assert!(finish(&args(&fx, false), &mut host).is_ok());
}

/// Data-main and pending data rows are both bound to the merge recorded in the GO cell.
#[test]
fn finish_refuses_a_saved_row_for_a_different_merge() {
    let fx = fixture();
    let mut first = Fake::new();
    first.data_checks = Outcome::Red {
        detail: "red".into(),
    };
    assert!(finish(&args(&fx, true), &mut first).is_err());
    sh_git(&fx.data, &["fetch", "-q", "origin"]);
    sh_git(
        &fx.data,
        &["checkout", "-qb", BRANCH, &format!("origin/{BRANCH}")],
    );
    let path = fx.data.join(row::DECISIONS_LOG);
    let log = fs::read_to_string(&path).unwrap();
    fs::write(&path, log.replace(MERGE, PREVIOUS)).unwrap();
    sh_git(&fx.data, &["commit", "-qam", "change saved merge"]);
    sh_git(&fx.data, &["push", "-q", "origin", BRANCH]);
    for published in [false, true] {
        if published {
            sh_git(&fx.data, &["push", "-q", "origin", "HEAD:main"]);
        }
        let mut host = Fake::new();
        let error = finish(&args(&fx, true), &mut host).unwrap_err();
        assert!(error.contains("saved GO row merge mismatch"), "{error}");
        for effect in ["go-row", "POST", "PUT", "evidence", "merge-close"] {
            assert!(!host.called(&[effect]), "{effect}");
        }
    }
}

/// A project-wide close waits until each train key has its deploy receipt.
#[test]
fn review_followup_failed_deploy_evidence_stops_merge_close() {
    let fx = fixture();
    let mut host = Fake::new();
    host.deploy_refused = Some(KEY_A);
    let error = finish(&args(&fx, true), &mut host).unwrap_err();
    assert!(error.contains(&format!(
        "FAIL {KEY_A}: deploy evidence: deploy receipt rejected"
    )));
    assert!(host.called(&["evidence", KEY_B]));
    assert!(!host.called(&["merge-close"]));
}

/// Commit a change to `path` on the data repository's main and push it.
fn land_on_main(fx: &Fixture, path: &str, change: impl Fn(&str) -> String) {
    let file = fx.data.join(path);
    let text = fs::read_to_string(&file).unwrap();
    fs::write(&file, change(&text)).unwrap();
    sh_git(&fx.data, &["commit", "-qam", "another row"]);
    sh_git(&fx.data, &["push", "-q", "origin", "main"]);
}

/// The train takes a fresh ID above the highest quoted row on protected main.
#[test]
fn train_finish_allocates_above_the_highest_quoted_id() {
    let fx = fixture();
    land_on_main(&fx, row::DECISIONS_LOG, |log| {
        format!("{log}\n~~~\n| D-9100 | plangraph | Quoted example. |\n~~~\n")
    });
    let text = finish(&args(&fx, false), &mut Fake::new())
        .unwrap()
        .join("\n");
    assert!(text.starts_with("DRY-RUN D-9101 GO #1347"), "{text}");
}

fn go_rows(fx: &Fixture) -> usize {
    sh_git(
        &fx.origin,
        &["show", &format!("main:{}", row::DECISIONS_LOG)],
    )
    .matches("GO #1347 ")
    .count()
}

/// A rehearsal reads rewritten history, while live closure requires a literal Keeper GO.
#[cfg(unix)]
#[test]
fn finish_resumes_a_go_row_after_the_project_history_was_rewritten() {
    let fx = fixture();
    let old_head = "a".repeat(40);
    let old_base = "b".repeat(40);
    let mut f = args(&fx, false);
    let base = std::mem::replace(&mut f.previous_main, old_base.clone());
    let mut host = Fake::new();
    host.rewrite = vec![
        (old_head.clone(), HEAD.into()),
        (old_base.clone(), base.clone()),
    ];
    land_on_main(&fx, row::DECISIONS_LOG, |log| {
        format!(
            "{log}\n| D-7171 | other | GO #1347 GO-HEAD {old_head} merged as {MERGE} (CI 123 green) |\n\
             | D-7172 | plangraph | GO #1347 GO-HEAD {old_head} merged as {MERGE} (CI 123 green) |\n"
        )
    });
    let text = finish(&f, &mut host).unwrap().join("\n");
    assert!(
        text.starts_with("DRY-RUN D-7172 GO #1347 keys=2 (row already on main)"),
        "{text}"
    );
    assert!(host.called(&["go-row", "check", "--exclude", &base, "--head", HEAD]));
    assert!(!host.called(&["--exclude", &old_base]));
    assert!(
        text.contains("apply blocked: Keeper closure requires a literal GO head"),
        "{text}"
    );

    f.apply = true;
    host.calls.clear();
    let error = finish(&f, &mut host).unwrap_err();
    assert!(
        error.contains("Keeper closure requires a literal GO head"),
        "{error}"
    );
    assert!(
        !host.called(&["go-row"]) && !host.called(&["evidence"]) && !host.called(&["merge-close"])
    );

    land_on_main(&fx, row::DECISIONS_LOG, |log| {
        format!(
            "{log}\n| D-7173 | plangraph | GO #1347 GO-HEAD {HEAD} merged as {MERGE} (CI 123 green) |\n"
        )
    });
    let text = finish(&f, &mut host).unwrap().join("\n");
    assert!(text.starts_with("APPLY D-7173 GO #1347"), "{text}");
    assert!(host.called(&["merge-close"]));

    host.calls.clear();
    host.rewrite.push((HEAD.into(), "c".repeat(40)));
    let error = finish(&f, &mut host).unwrap_err();
    assert!(
        error.contains("Keeper closure requires a literal GO head"),
        "{error}"
    );
    assert!(
        !host.called(&["go-row"]) && !host.called(&["evidence"]) && !host.called(&["merge-close"])
    );
}

#[test]
fn a_rerun_after_a_red_data_pr_merges_that_pr_and_keeps_its_decision() {
    let fx = fixture();
    let mut first = Fake::new();
    first.data_checks = Outcome::Red {
        detail: "run=5 conclusion=failure".into(),
    };
    assert!(finish(&args(&fx, true), &mut first).is_err());
    let pushed = sh_git(&fx.origin, &["rev-parse", BRANCH]);
    // Another session lands D-7175 meanwhile: a fresh row would now take D-7176.
    land_on_main(&fx, row::DECISIONS_LOG, |log| {
        log.replace(
            "|---|---|---|\n",
            "|---|---|---|\n| D-7175 | plangraph | other |\n",
        )
    });
    let mut second = Fake::new();
    second.open_pr = Some((BRANCH, 894));
    let text = finish(&args(&fx, true), &mut second).unwrap().join("\n");
    assert!(
        text.starts_with(
            "APPLY D-7171 GO #1347 keys=2 (row pushed on land/d7171-go-1347, PR not merged)"
        ),
        "{text}"
    );
    assert!(
        !second.called(&["worktree"]) && !second.called(&["POST"]),
        "{:?}",
        second.calls
    );
    assert!(second.called(&["wait", "o/router-data", "894"]));
    let sha = format!("sha={pushed}");
    assert!(second.called(&["PUT", "repos/o/router-data/pulls/894/merge", &sha]));
    assert!(second.called(&["merge-close", "--project", "plangraph"]));
    assert!(!second.called(&["close-merged"]));
    assert_eq!(
        sh_git(&fx.origin, &["rev-parse", BRANCH]),
        pushed,
        "no second push"
    );
}

#[test]
fn a_rerun_after_the_row_merged_closes_only_the_open_keys_without_a_second_row() {
    let fx = fixture();
    let mut first = Fake::new();
    first.close_fails = true;
    let error = finish(&args(&fx, true), &mut first).unwrap_err();
    assert!(
        error.contains("FAIL merge-close plangraph: keeper unavailable"),
        "{error}"
    );
    // The data PR merged: its row is on main now.
    sh_git(&fx.data, &["fetch", "-q", "origin"]);
    sh_git(
        &fx.data,
        &["merge", "-q", "--no-edit", &format!("origin/{BRANCH}")],
    );
    sh_git(&fx.data, &["push", "-q", "origin", "main"]);
    assert_eq!(go_rows(&fx), 1);
    let mut second = Fake::new();
    second.done = vec![KEY_A];
    let text = finish(&args(&fx, true), &mut second).unwrap().join("\n");
    assert!(
        text.starts_with("APPLY D-7171 GO #1347 keys=2 (row already on main)"),
        "{text}"
    );
    assert!(text.contains(&format!("already done {KEY_A}")), "{text}");
    assert!(text.contains("merged-not-done=0"), "{text}");
    assert!(
        second.called(&["go-row", "check", "--row"]),
        "the merged cell is checked again"
    );
    assert!(!second.called(&["close-merged"]));
    assert!(second.called(&["merge-close", "--project", "plangraph"]));
    assert!(!second.called(&["evidence", KEY_A]));
    assert!(second.called(&["evidence", KEY_B]));
    for write in [&["worktree"][..], &["POST"], &["PUT"], &["push"]] {
        assert!(!second.called(write), "rerun made a {write:?} call");
    }
    assert_eq!(go_rows(&fx), 1, "one GO row for the train");
}

#[test]
fn a_dry_run_names_the_stage_it_would_resume_from() {
    let fx = fixture();
    let mut first = Fake::new();
    first.data_checks = Outcome::Timeout {
        detail: "deadline 60s".into(),
    };
    assert!(finish(&args(&fx, true), &mut first).is_err());
    let text = finish(&args(&fx, false), &mut Fake::new())
        .unwrap()
        .join("\n");
    assert!(
        text.starts_with("DRY-RUN D-7171 GO #1347 keys=2 (row pushed on land/d7171-go-1347"),
        "{text}"
    );
    assert!(
        text.contains("cell: (11:52Z, date -u) GO #1347 GO-HEAD "),
        "{text}"
    );
}

#[test]
fn a_pushed_row_whose_decision_another_row_took_is_written_again_with_a_fresh_one() {
    let fx = fixture();
    let mut first = Fake::new();
    first.data_checks = Outcome::Red {
        detail: "run=5 conclusion=failure".into(),
    };
    assert!(finish(&args(&fx, true), &mut first).is_err());
    // Another landing took D-7171 on main while the row's PR was red.
    land_on_main(&fx, row::DECISIONS_LOG, |log| {
        log.replace(
            "|---|---|---|\n",
            "|---|---|---|\n| D-7171 | plangraph | other |\n",
        )
    });
    let mut second = Fake::new();
    second.open_pr = Some((BRANCH, 893));
    let text = finish(&args(&fx, true), &mut second).unwrap().join("\n");
    assert!(
        text.starts_with(
            "APPLY D-7172 GO #1347 keys=2 (new row: D-7171 of land/d7171-go-1347 is taken on main)"
        ),
        "{text}"
    );
    let renumbered = "land/d7172-go-1347";
    let log = sh_git(
        &fx.origin,
        &["show", &format!("{renumbered}:{}", row::DECISIONS_LOG)],
    );
    let rows: Vec<&str> = log.lines().filter(|l| l.starts_with("| D-")).collect();
    assert!(
        rows[0].starts_with("| D-7172 | plangraph | (11:52Z, date -u) GO #1347 "),
        "{log}"
    );
    assert_eq!(rows[1], "| D-7171 | plangraph | other |");
    assert!(second.called(&["POST", &format!("head={renumbered}")]));
    assert!(second.called(&["PATCH", "repos/o/router-data/pulls/893", "state=closed"]));
    assert!(
        text.contains("closed stale data PR #893 (land/d7171-go-1347)"),
        "{text}"
    );
    assert!(second.called(&["merge-close", "--project", "plangraph"]));
    assert!(!second.called(&["close-merged"]));
}

#[test]
fn a_schema_raising_train_includes_migration_in_the_go_row() {
    let fx = fixture();
    let mut host = Fake::new();
    host.migration = Some(29);
    let text = finish(&args(&fx, false), &mut host).unwrap().join("\n");
    assert!(
        text.contains("; MIGRATION 29; GO-KEYS "),
        "expected MIGRATION 29 in dry-run row: {text}"
    );
}
use super::trailer_tests::{go_row_command, test_python};

/// Run the finish command's local evidence readers against a synthetic train.
struct TrailerHost {
    fake: Fake,
    head: String,
}

impl Host for TrailerHost {
    fn run(&mut self, command: Command) -> Result<String, String> {
        let args: Vec<_> = command.get_args().collect();
        if args.starts_with(&[std::ffi::OsStr::new("pr"), std::ffi::OsStr::new("view")]) {
            return self
                .fake
                .run(command)
                .map(|view| view.replace(HEAD, &self.head));
        }
        if args.first().is_some_and(|arg| *arg == "go-row") {
            return RealHost.run(go_row_command(args));
        }
        if args.iter().any(|arg| *arg == "-c") {
            let mut python = test_python::command();
            python.args(args);
            return RealHost.run(python);
        }
        self.fake.run(command)
    }

    fn tests_run(&mut self, _: &str, _: &str, head: &str) -> Result<Option<Run>, String> {
        assert_eq!(head, self.head);
        let mut run = self.fake.run.clone();
        run.head_sha = self.head.clone();
        Ok(Some(run))
    }

    fn wait_pr(&mut self, slug: &str, pr: u64, workflow: &str, deadline: Duration) -> Outcome {
        self.fake.wait_pr(slug, pr, workflow, deadline)
    }

    fn time(&self) -> String {
        self.fake.time()
    }
}

#[test]
fn finish_checks_legacy_trailer_twins_and_reports_the_commit_of_a_lone_bare_key() {
    let fx = fixture();
    let mut f = args(&fx, false);
    let commit = |message| {
        sh_git(
            &fx.train,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.test",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                message,
            ],
        );
        sh_git(&fx.train, &["rev-parse", "HEAD"])
    };
    f.previous_main = commit("base");
    let mut host = TrailerHost {
        fake: Fake::new(),
        head: commit("legacy\n\nPlan-Item: LEGACY\nPlan-Item: plangraph:LEGACY"),
    };
    let text = finish(&f, &mut host).unwrap().join("\n");
    assert!(text.contains("GO-KEYS [plangraph:LEGACY]"), "{text}");
    host.head = commit("unpaired\n\nPlan-Item: UNPAIRED");
    let error = finish(&f, &mut host).unwrap_err();
    assert!(
        error.contains("UNPAIRED") && error.contains(&host.head),
        "{error}"
    );
}
