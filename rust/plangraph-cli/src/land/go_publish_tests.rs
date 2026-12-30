use super::*;
use crate::land::build_tests::{g, Fx};
use crate::wait::Outcome;
use std::process::Command;

#[derive(Default)]
struct RowHost {
    closed: bool,
    merged: Option<String>,
    observe_crlf: bool,
    saw_crlf: bool,
}

impl Host for RowHost {
    /// Only the expected GitHub operations are needed after reading the local branch.
    fn run(&mut self, mut command: Command) -> Result<String, String> {
        if command.get_program() == "git" && self.observe_crlf {
            let args = command.get_args().collect::<Vec<_>>();
            let tree = args
                .iter()
                .any(|arg| *arg == "worktree")
                .then(|| {
                    args.windows(2)
                        .find(|pair| pair[0] == "--detach")
                        .map(|pair| Path::new(pair[1]).to_owned())
                })
                .flatten();
            command
                .env("GIT_AUTHOR_NAME", "Fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
                .env("GIT_COMMITTER_NAME", "Fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid");
            let stdout = RealHost.run(command)?;
            if let Some(tree) = tree {
                let log = std::fs::read(tree.join(DECISIONS_LOG)).unwrap();
                self.saw_crlf = log.windows(2).any(|pair| pair == b"\r\n");
            }
            return Ok(stdout);
        }
        assert_eq!(command.get_program(), "gh");
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect();
        if args.iter().any(|arg| arg.contains("pulls?state=open")) {
            return Ok(r#"[{"number":3}]"#.into());
        }
        if args.contains(&"PATCH") {
            self.closed = true;
            return Ok("{}".into());
        }
        assert!(args.contains(&"PUT"), "{args:?}");
        self.merged = args
            .iter()
            .find_map(|arg| arg.strip_prefix("sha="))
            .map(str::to_owned);
        Ok(r#"{"merged":true}"#.into())
    }

    fn tests_run(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<Option<crate::wait_ci::Run>, String> {
        unreachable!()
    }

    fn wait_pr(&mut self, _: &str, _: u64, _: &str, _: std::time::Duration) -> Outcome {
        Outcome::Green {
            detail: String::new(),
        }
    }

    fn time(&self) -> String {
        unreachable!()
    }
}

/// Real publication must handle a CRLF checkout of a protected LF blob and preserve replay bytes.
#[test]
fn computed_go_publishes_through_a_crlf_worktree() {
    let fx = Fx::new();
    let root = fx.path();
    let mut evidence = crate::land::go_verify_tests::green();
    evidence.manifest = "a".repeat(64);
    let log = "| id | project | decision |\n|---|---|---|\n| D-41 | fixture | historical bytes |\n";
    std::fs::create_dir_all(root.join("router/docs")).unwrap();
    let first = fx.commit(&fx.base(), DECISIONS_LOG, log);
    let tip = fx.commit(
        &first,
        ".gitattributes",
        &format!("{DECISIONS_LOG} text eol=crlf\n"),
    );
    g(root, &["update-ref", "refs/heads/main", &tip]);
    let remote = tempfile::tempdir().unwrap();
    let bare = remote.path().join("fixture.git");
    let origin = bare.to_str().unwrap();
    g(root, &["clone", "-q", "--bare", ".", origin]);
    g(root, &["remote", "add", "origin", origin]);
    assert_eq!(decision_snapshot(root).unwrap(), (tip.clone(), log.into()));
    let statement = cell(&evidence, &["fixture:READY".into()]);
    let table_row = rows::table_row(42, "fixture", &statement);
    let branch = row_branch(42, evidence.pr, &tip, &table_row);
    let f = row_finish(root, evidence.pr);
    let mut host = RowHost {
        observe_crlf: true,
        ..RowHost::default()
    };
    for _ in 0..2 {
        assert_eq!(
            publish_row(
                &f,
                &mut host,
                "fixture/decisions",
                &branch,
                42,
                &tip,
                log,
                &table_row,
                &mut |_| Ok(())
            )
            .unwrap(),
            3
        );
    }
    assert!(host.saw_crlf, "Git did not create a CRLF worktree");
    let reference = format!("refs/heads/{branch}:{DECISIONS_LOG}");
    let pushed = git::bytes(&bare, &["cat-file", "blob", &reference]).unwrap();
    assert_eq!(
        pushed,
        rows::insert_row(log, &table_row).unwrap().into_bytes()
    );
    assert_eq!(
        readback(
            std::str::from_utf8(&pushed).unwrap(),
            "fixture",
            &statement,
            &evidence
        )
        .unwrap(),
        Some(42)
    );
}

/// The row prepared for publication cannot reuse an ID seen in a quoted example.
#[test]
fn computed_go_allocates_above_the_highest_quoted_id() {
    let log = "| D-41 | demo | Existing. |\n~~~\n| D-9100 | demo | Quoted example. |\n~~~\n";
    let (decision, row) = new_log_row(log, "demo", "GO #7");
    assert_eq!(decision, 9101);
    assert_eq!(row, "| D-9101 | demo | GO #7 |");
}

/// A rewritten protected main cannot supply the snapshot used to publish a GO.
#[test]
fn publication_refuses_rewritten_decisions_main() {
    let fx = Fx::new();
    let root = fx.path();
    let base = fx.base();
    std::fs::create_dir_all(root.join("router/docs")).unwrap();
    let first = fx.commit(&base, DECISIONS_LOG, "| D-41 | fixture | first |\n");
    std::fs::create_dir_all(root.join("router/docs")).unwrap();
    let rewritten = fx.commit(&base, DECISIONS_LOG, "| D-42 | fixture | rewritten |\n");
    g(root, &["remote", "add", "origin", "."]);
    g(root, &["update-ref", "refs/heads/main", &first]);
    assert_eq!(decision_snapshot(root).unwrap().0, first);
    g(root, &["update-ref", "refs/heads/main", &rewritten]);
    assert!(decision_snapshot(root).is_err());
    assert_eq!(g(root, &["rev-parse", "refs/remotes/origin/main"]), first);
    g(
        root,
        &["config", "--local", "fetch.showForcedUpdates", "false"],
    );
    assert!(decision_snapshot(root).is_err());
    assert_eq!(g(root, &["rev-parse", "refs/remotes/origin/main"]), first);

    let waiver_snapshot =
        crate::land::go_publish_snapshot::decision_snapshot_at(root, DECISIONS_LOG, true, |args| {
            crate::decision_ledger::transfer::data_origin_bytes(
                root,
                args,
                std::time::Duration::from_secs(10),
            )
        })
        .unwrap();
    assert_eq!(waiver_snapshot.0, rewritten);
    assert!(waiver_snapshot.1.contains("rewritten"));
}

/// A local replacement object cannot supply bytes for the remote's protected commit.
#[test]
fn publication_reads_the_original_protected_object() {
    let fx = Fx::new();
    let root = fx.path();
    let base = fx.base();
    std::fs::create_dir_all(root.join("router/docs")).unwrap();
    let original = "| D-41 | fixture | original |\n";
    let main = fx.commit(&base, DECISIONS_LOG, original);
    std::fs::create_dir_all(root.join("router/docs")).unwrap();
    let replacement = fx.commit(&base, DECISIONS_LOG, "| D-42 | fixture | substitute |\n");
    g(root, &["remote", "add", "origin", "."]);
    g(root, &["update-ref", "refs/heads/main", &main]);
    g(root, &["replace", &main, &replacement]);
    assert_eq!(decision_snapshot(root).unwrap(), (main, original.into()));
}

/// Start a row on old main, then merge the newer protected decisions main into the row branch.
#[test]
fn computed_publication_handles_row_branches_updated_from_main() {
    row_branches_updated_from_main(|root| {
        g(root, &["remote", "add", "origin", "."]);
    });
}

/// A stale branch on malformed history cannot block or supply a verified current row.
#[test]
fn computed_publication_continues_after_repairing_a_stale_branch_base() {
    computed_publication_after_unusable_branch(false);
}

/// A historical tree at the log path cannot prove stale ownership or block publication.
#[test]
fn computed_publication_ignores_a_directory_in_a_stale_branch() {
    computed_publication_after_unusable_branch(true);
}

/// Publish from the same verified protected source for either kind of stale branch.
fn computed_publication_after_unusable_branch(directory: bool) {
    let fx = Fx::new();
    let root = fx.path();
    let mut evidence = crate::land::go_verify_tests::green();
    evidence.manifest = "a".repeat(64);
    let header = "Decisions\u{2028}History\n| id | project | decision |\n|---|---|---|\n";
    let old_log = if directory {
        header.to_owned()
    } else {
        format!("{header}~~~\n")
    };
    std::fs::create_dir_all(root.join("router/docs")).unwrap();
    let old = fx.commit(&fx.base(), DECISIONS_LOG, &old_log);
    let row = rows::table_row(42, "fixture", &cell(&evidence, &["fixture:READY".into()]));
    let stale = row_branch(42, evidence.pr, &old, &row);
    let stale_head = if directory {
        g(root, &["checkout", "-q", "--detach", &old]);
        let path = root.join(DECISIONS_LOG);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("example"), &row).unwrap();
        g(root, &["add", "-A"]);
        g(
            root,
            &["commit", "-qm", "replace the draft ledger with a tree"],
        );
        let head = g(root, &["rev-parse", "HEAD"]);
        g(root, &["checkout", "-q", "main"]);
        head
    } else {
        fx.commit(&old, DECISIONS_LOG, &format!("{header}{row}\n~~~\n"))
    };
    g(root, &["branch", &stale, &stale_head]);
    let repaired = if directory {
        format!("{header}\n")
    } else {
        header.to_owned()
    };
    let tip = fx.commit(&old, DECISIONS_LOG, &repaired);
    let header = repaired.as_str();
    let current = row_branch(42, evidence.pr, &tip, &row);
    let current_head = fx.commit(
        &tip,
        DECISIONS_LOG,
        &rows::insert_row(header, &row).unwrap(),
    );
    g(root, &["branch", &current, &current_head]);
    g(root, &["update-ref", "refs/heads/main", &tip]);
    g(root, &["remote", "add", "origin", "."]);
    assert_eq!(
        decision_snapshot(root).unwrap(),
        (tip.clone(), header.into())
    );

    let f = row_finish(root, evidence.pr);
    let mut host = RowHost::default();
    stale_rows::close(
        &f,
        &mut host,
        "fixture/decisions",
        &current,
        &tip,
        &evidence,
    )
    .unwrap();
    assert!(!host.closed, "the malformed branch did not prove ownership");
    assert_eq!(
        publish_row(
            &f,
            &mut host,
            "fixture/decisions",
            &current,
            42,
            &tip,
            header,
            &row,
            &mut |_| Ok(())
        )
        .unwrap(),
        3
    );
    assert_eq!(host.merged.as_deref(), Some(current_head.as_str()));
}

/// Check both the stale close and the pending merge against the selected origin.
fn row_branches_updated_from_main(install_origin: impl FnOnce(&Path)) {
    let fx = Fx::new();
    let root = fx.path();
    let mut evidence = crate::land::go_verify_tests::green();
    evidence.manifest = "a".repeat(64);
    let initial = "# Decisions\n\n| id | project | decision |\n|---|---|---|\n| D-41 | fixture | existing |\n";
    std::fs::create_dir_all(root.join("router/docs")).unwrap();
    std::fs::write(root.join(DECISIONS_LOG), initial).unwrap();
    g(root, &["add", DECISIONS_LOG]);
    g(root, &["commit", "-qm", "initial decisions"]);
    let old_main = fx.base();
    let row = rows::table_row(42, "fixture", &cell(&evidence, &["fixture:READY".into()]));
    let introduced = fx.commit(
        &old_main,
        DECISIONS_LOG,
        &rows::insert_row(initial, &row).unwrap(),
    );
    let tip = fx.commit(&old_main, "log.txt", "protected main advanced\n");
    g(root, &["update-ref", "refs/heads/main", &tip]);
    let current = row_branch(42, evidence.pr, &tip, &row);
    let stale = row_branch(42, evidence.pr, &old_main, &row);
    g(root, &["switch", "-qc", &stale, &introduced]);
    g(root, &["merge", "-q", "--no-edit", "main"]);
    g(root, &["switch", "-qc", &current, "main"]);
    g(root, &["merge", "-q", "--no-edit", &introduced]);
    let head = g(root, &["rev-parse", "HEAD"]);
    install_origin(root);
    let f = row_finish(root, evidence.pr);
    let mut host = RowHost::default();
    stale_rows::close(
        &f,
        &mut host,
        "fixture/decisions",
        &current,
        &tip,
        &evidence,
    )
    .unwrap();
    assert!(host.closed, "the stale merge-updated row PR was left open");
    assert_eq!(
        publish_row(
            &f,
            &mut host,
            "fixture/decisions",
            &current,
            42,
            &tip,
            initial,
            &row,
            &mut |_| Ok(())
        )
        .unwrap(),
        3
    );
    assert_eq!(host.merged.as_deref(), Some(head.as_str()));
    let unrelated = fx.commit(&head, "shared.txt", "unrelated branch edit\n");
    assert!(stale_rows::row_fork(root, &tip, &unrelated)
        .unwrap()
        .is_none());
}

/// Share the local data publication fixture settings for stale-branch tests.
fn row_finish(root: &Path, pr: u64) -> Finish {
    Finish {
        pr,
        repo: root.into(),
        data_repo: root.into(),
        previous_main: String::new(),
        deploys: vec![],
        note: None,
        by: String::new(),
        project: None,
        keeper_router: vec![],
        keeper_l1: vec![],
        data_workflow: String::new(),
        data_deadline: std::time::Duration::ZERO,
        apply: true,
    }
}

/// The exact serialized row survives read-back and a reused decision ID is refused.
#[test]
fn computed_row_readback_binds_the_ci_attempt() {
    let mut e = crate::land::go_verify_tests::green();
    e.manifest = "a".repeat(64);
    e.replay.manifest.clone_from(&e.manifest);
    e.delta.as_mut().unwrap().manifest.clone_from(&e.manifest);
    let keys = vec!["name:READY".to_owned()];
    let decision = cell(&e, &keys);
    let row = rows::table_row(42, "name", &decision);
    assert_eq!(readback(&row, "name", &decision, &e).unwrap(), Some(42));
    e.approvals[0].computed = computed(&decision, &e.repo).unwrap();
    assert!(go_verify::verify(&e, &Pins::protected().unwrap()).is_empty());
    let mut newer = e.clone();
    newer.ci.attempt += 1;
    newer.ci.latest_attempt += 1;
    for job in &mut newer.ci.jobs {
        job.attempt += 1;
    }
    assert_eq!(
        go_verify::verify(&newer, &Pins::protected().unwrap())[0].code,
        "approval_missing"
    );
    assert_eq!(
        readback(&row, "name", &cell(&newer, &keys), &newer).unwrap(),
        None
    );
    let duplicate = format!("{row}\n| D-42 | name | unrelated |");
    assert!(readback(&duplicate, "name", &decision, &e).is_err());
}

/// Log publication must stop before allocating another D-id for the withdrawn cell.
#[test]
fn log_computed_go_refuses_withdrawal_list_receipt() {
    let e = crate::land::go_verify_tests::green();
    let cell = cell(&e, &["name:READY".into()]);
    let row = rows::table_row(42, "name", &cell);
    let log = format!("{row}\n| D-44 | name | Withdraws D-41 and D-42. |");
    assert_eq!(
        readback(&log, "name", &cell, &e).unwrap_err(),
        "D-42 is withdrawn or superseded"
    );
    let correction = format!("{log}\n{}", rows::table_row(45, "name", &cell));
    assert_eq!(readback(&correction, "name", &cell, &e).unwrap(), Some(45));
    let hidden = format!("~~~\n{row}\n~~~\n| D-44 | name | Withdraws D-42. |");
    assert!(readback(&hidden, "name", &cell, &e)
        .unwrap_err()
        .contains("withdrawn"));
    let replacement = rows::table_row(45, "name", &cell);
    assert_eq!(
        readback(&format!("{hidden}\n{replacement}"), "name", &cell, &e).unwrap(),
        Some(45)
    );
    let duplicate = format!("{hidden}\n{replacement}\n~~~\n| D-45 | name | example |\n~~~");
    assert!(readback(&duplicate, "name", &cell, &e)
        .unwrap_err()
        .contains("ambiguous"));

    let example = format!(
        "{row}\n~~~\n```\n| D-42 | name | example only |\n| D-44 | name | Withdraws D-42 |\n~~~"
    );
    assert!(readback(&example, "name", &cell, &e).is_err());
    let legacy_withdrawal = format!("{row}\n~~~\n```\n| D-44 | name | Withdraws D-42 |\n~~~");
    assert!(readback(&legacy_withdrawal, "name", &cell, &e)
        .unwrap_err()
        .contains("withdrawn"));
    let physical_duplicate = format!("{row}\n~~~\n| D-42 | name | quoted example |\n~~~");
    assert!(readback(&physical_duplicate, "name", &cell, &e)
        .unwrap_err()
        .contains("ambiguous"));
}

/// A broken log stops both GO duplicate checks and the publication callback.
#[test]
fn go_publish_duplicate_guard_refuses_unclosed_fences_without_writing() {
    let e = crate::land::go_verify_tests::green();
    let cell = cell(&e, &["name:READY".into()]);
    let row = rows::table_row(42, "name", &cell);
    for (line, log) in crate::decision_ledger::open_fence_positions(&row) {
        let writes = std::cell::Cell::new(0);
        let published = stale_rows::publish_keeper(
            "name",
            &cell,
            &e,
            || Ok(log.clone()),
            || Ok(()),
            || {
                writes.set(writes.get() + 1);
                Ok(43)
            },
        );
        assert_eq!(writes.get(), 0, "{log}");
        let expected = format!("unclosed code fence in decision log at line {line}");
        assert_eq!(published.unwrap_err(), expected);
        assert_eq!(readback(&log, "name", &cell, &e).unwrap_err(), expected);
    }
}

/// A moved decisions tip gets a fresh branch even if it allocated no new decision ID.
#[test]
fn computed_publication_branch_changes_with_its_bound_snapshot() {
    let row = rows::table_row(42, "fixture", "GO #7");
    let first = row_branch(42, 7, &"a".repeat(40), &row);
    assert_eq!(first, row_branch(42, 7, &"a".repeat(40), &row));
    assert_ne!(first, row_branch(42, 7, &"b".repeat(40), &row));
    assert_ne!(first, row_branch(42, 7, &"a".repeat(40), "another row"));
}

#[cfg(unix)]
#[path = "go_publish_https_tests.rs"]
mod https;
