use crate::step_runner::*;
use crate::step_runner_log::{journal_row, StepLog};
use crate::step_runner_shell::*;
use pg_worker_core::batch_steps::*;
use pg_worker_core::run::chain_record::LandingCi;
use std::{collections::VecDeque, path::Path};

const BASE: &str = "0000000000000000000000000000000000000000";
const HEAD: &str = "1111111111111111111111111111111111111111";
const FIXED: &str = "2222222222222222222222222222222222222222";

fn inputs() -> Inputs {
    Inputs {
        repo: "demo/repo".into(),
        batch_key: "batch-1".into(),
        items: vec!["demo:ITEM".into()],
        base: BASE.into(),
        brief: "brief-1".into(),
    }
}

/// Scripted actions: `fail` holds step names whose next attempts fail, `verdicts` the reviews.
#[derive(Default)]
struct Script {
    calls: Vec<&'static str>,
    fail: VecDeque<(&'static str, &'static str)>,
    verdicts: VecDeque<Verdict>,
    green: bool,
    stamp: &'static str,
    fixes: u8,
    review_wait: Option<String>,
}

impl Script {
    fn new(verdicts: &[Verdict]) -> Self {
        Self {
            verdicts: verdicts.iter().copied().collect(),
            green: true,
            stamp: "stamp",
            ..Self::default()
        }
    }
    fn enter(&mut self, name: &'static str) -> Result<(), String> {
        self.calls.push(name);
        match self.fail.front() {
            Some((step, reason)) if *step == name => {
                let reason = reason.to_string();
                self.fail.pop_front();
                Err(reason)
            }
            _ => Ok(()),
        }
    }
}

impl StepActions for Script {
    fn claim(&mut self, _: &[String]) -> Result<Claim, String> {
        self.enter("claim")?;
        Ok(Claim {
            claim: "claim-1".into(),
        })
    }
    fn worktree(&mut self, _: &str, _: &str) -> Result<Worktree, String> {
        self.enter("worktree")?;
        Ok(Worktree {
            worktree: "wt-1".into(),
        })
    }
    fn write(&mut self, _: &str, _: &str) -> Result<Write, String> {
        self.enter("write")?;
        Ok(Write {
            head: HEAD.into(),
            session: "session-1".into(),
        })
    }
    fn fast_checks(&mut self, head: &str) -> Result<FastChecks, String> {
        self.enter("fast_checks")?;
        Ok(FastChecks {
            stamp: format!("{}-{}", self.stamp, &head[..2]),
        })
    }
    fn review_attempt(&mut self, head: &str, _: &str) -> Result<ReviewAttempt, String> {
        if let Err(reason) = self.enter("review") {
            return if reason.starts_with("base_stale:") {
                Ok(ReviewAttempt::Waiting(reason))
            } else {
                Err(reason)
            };
        }
        if let Some(reason) = self.review_wait.take() {
            return Ok(ReviewAttempt::Waiting(reason));
        }
        let verdict = self.verdicts.pop_front().unwrap_or(Verdict::Accept);
        Ok(ReviewAttempt::Decided(Review {
            verdict,
            review: format!("review-{}", &head[..2]),
        }))
    }
    fn fix(&mut self, _: &str, _: &str, _: &str) -> Result<Fix, String> {
        self.enter("fix")?;
        self.fixes += 1;
        // Every fix round commits a new head.
        Ok(Fix {
            head: char::from(b'1' + self.fixes).to_string().repeat(40),
        })
    }
    fn push(&mut self, _: &str, _: &str, _: &str) -> Result<Push, String> {
        self.enter("push")?;
        Ok(Push { pr: 7 })
    }
    fn ci_class(&mut self, _: &str, _: u64) -> Result<CiClass, String> {
        self.enter("ci_class")?;
        let classification = if self.green {
            Classification::Green
        } else {
            Classification::Red
        };
        Ok(CiClass {
            classification,
            evidence: LandingCi::Workflow { run: 9, attempt: 1 },
        })
    }
    fn handover(&mut self, _: &str, pr: u64, _: &LandingCi) -> Result<Handover, String> {
        self.enter("handover")?;
        Ok(Handover { pr })
    }
}

#[derive(Default)]
struct Rows(Vec<usize>);

impl StageSink for Rows {
    fn record(&mut self, steps: &BatchSteps) -> Result<(), String> {
        self.0.push(steps.rows.len());
        Ok(())
    }
}

/// Moving review bases spend the native retry budget, including across a saved restart.
#[test]
fn review_base_stale_retries_stop_at_the_native_review_try_budget() {
    let reason = "base_stale: fixture basis moved";
    let mut runner = Runner::new(inputs(), Limits::default());
    let mut script = Script::new(&[Verdict::Accept]);
    script.fail.extend([("review", reason); 3]);
    let outcome = runner.run(&mut script, &mut Rows::default(), &mut tick());
    assert_eq!(
        outcome,
        Outcome::Failed {
            step: "review",
            step_index: 4,
            reason: reason.into()
        }
    );
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|&&call| call == "review")
            .count(),
        3
    );
    let saved = serde_json::to_vec(runner.steps()).unwrap();
    let prefix: BatchSteps = serde_json::from_slice(&saved).unwrap();
    assert_eq!(prefix.rows.last().unwrap().stage.attempt, 3);
    let mut resumed = Runner::resume(inputs(), Limits::default(), prefix).unwrap();
    assert_eq!(
        resumed.run(&mut script, &mut Rows::default(), &mut tick()),
        outcome
    );
    assert_eq!(script.calls.last(), Some(&"review"));
    assert_eq!(
        script
            .calls
            .iter()
            .filter(|&&call| call == "review")
            .count(),
        3
    );
}

fn tick() -> impl FnMut() -> i64 {
    let mut now = 1000;
    move || {
        now += 10;
        now
    }
}

fn names(runner: &Runner) -> Vec<&'static str> {
    runner
        .steps()
        .rows
        .iter()
        .map(|row| step_name(&row.step))
        .collect()
}

#[test]
fn one_list_runs_from_claim_to_handover_with_a_stage_row_per_step() {
    let mut actions = Script::new(&[Verdict::RequestChanges, Verdict::Accept]);
    let (mut runner, mut sink) = (Runner::new(inputs(), Limits::default()), Rows::default());
    let outcome = runner.run(&mut actions, &mut sink, &mut tick());
    assert_eq!(
        outcome,
        Outcome::Queued {
            head: FIXED.into(),
            pr: 7
        }
    );
    assert_eq!(
        names(&runner),
        [
            "claim",
            "worktree",
            "write",
            "fast_checks",
            "review",
            "fix",
            "fast_checks",
            "review",
            "push",
            "ci_class",
            "handover"
        ]
    );
    assert_eq!(
        sink.0,
        (1..=11).collect::<Vec<_>>(),
        "one sink call per step, in order"
    );
    let stages: Vec<_> = runner
        .steps()
        .rows
        .iter()
        .map(|row| (row.stage.step_index, row.stage.attempt))
        .collect();
    assert_eq!(stages, (0..11).map(|index| (index, 1)).collect::<Vec<_>>());
    runner.steps().validate().unwrap();
}

#[test]
fn a_failed_attempt_is_a_row_and_the_step_is_retried() {
    let mut actions = Script::new(&[]);
    actions.fail.push_back(("worktree", "disk full"));
    let mut runner = Runner::new(inputs(), Limits::default());
    runner.run(&mut actions, &mut Rows::default(), &mut tick());
    let rows = &runner.steps().rows;
    assert_eq!((rows[1].stage.step_index, rows[1].stage.attempt), (1, 1));
    assert!(
        matches!(&rows[1].step, Step::Worktree { result: ResultOf::Failed { reason }, .. } if reason == "disk full")
    );
    assert_eq!((rows[2].stage.step_index, rows[2].stage.attempt), (1, 2));
}

#[test]
fn a_step_that_keeps_failing_stops_the_batch_with_its_reason() {
    let mut actions = Script::new(&[]);
    actions
        .fail
        .extend([("fast_checks", "clippy"), ("fast_checks", "")]);
    let mut runner = Runner::new(inputs(), Limits::default());
    let outcome = runner.run(&mut actions, &mut Rows::default(), &mut tick());
    assert_eq!(
        outcome,
        Outcome::Failed {
            step: "fast_checks",
            step_index: 3,
            reason: "step failed without a reason".into()
        }
    );
    assert_eq!(
        actions
            .calls
            .iter()
            .filter(|call| **call == "fast_checks")
            .count(),
        2
    );
}

/// Restoring the checkpoint cannot spend another paid review after the cap.
#[test]
fn a_spent_review_budget_stays_spent_on_resume() {
    let mut actions = Script::new(&[]);
    actions.fail.extend([
        ("review", "no verdict line"),
        ("review", "review tests unavailable"),
    ]);
    let mut runner = Runner::new(inputs(), Limits::default());
    let outcome = runner.run(&mut actions, &mut Rows::default(), &mut tick());
    assert!(matches!(outcome, Outcome::Failed { step: "review", .. }));
    let checkpoint = serde_json::to_value(runner.steps()).unwrap();
    let prefix = serde_json::from_value(checkpoint).unwrap();
    let mut resumed = Runner::resume(inputs(), Limits::default(), prefix).unwrap();
    let mut actions = Script::new(&[]);
    assert_eq!(
        resumed.run(&mut actions, &mut Rows::default(), &mut tick()),
        outcome
    );
    assert!(actions.calls.is_empty());
}

#[test]
fn a_red_ci_class_ends_the_list_without_a_handover() {
    let mut actions = Script::new(&[]);
    actions.green = false;
    let mut runner = Runner::new(inputs(), Limits::default());
    let outcome = runner.run(&mut actions, &mut Rows::default(), &mut tick());
    assert_eq!(
        outcome,
        Outcome::CiRed {
            head: HEAD.into(),
            pr: 7
        }
    );
    assert!(!actions.calls.contains(&"handover"));
}

#[test]
fn fix_rounds_stop_at_the_limit_before_the_next_fix_runs() {
    let mut actions = Script::new(&[Verdict::RequestChanges; 5]);
    let limits = Limits {
        attempts: 2,
        fix_rounds: 2,
    };
    let mut runner = Runner::new(inputs(), limits);
    let outcome = runner.run(&mut actions, &mut Rows::default(), &mut tick());
    assert_eq!(outcome, Outcome::FixRoundsExhausted { rounds: 2 });
    assert_eq!(
        actions.calls.iter().filter(|call| **call == "fix").count(),
        2
    );
}

#[test]
fn output_the_contract_refuses_is_not_recorded() {
    let actions = Script::new(&[]);
    // An action that returns a blank stamp, which the contract refuses.
    struct Blank(Script);
    impl StepActions for Blank {
        fn claim(&mut self, i: &[String]) -> Result<Claim, String> {
            self.0.claim(i)
        }
        fn worktree(&mut self, c: &str, b: &str) -> Result<Worktree, String> {
            self.0.worktree(c, b)
        }
        fn write(&mut self, w: &str, b: &str) -> Result<Write, String> {
            self.0.write(w, b)
        }
        fn fast_checks(&mut self, _: &str) -> Result<FastChecks, String> {
            Ok(FastChecks { stamp: " ".into() })
        }
        fn review_attempt(&mut self, h: &str, s: &str) -> Result<ReviewAttempt, String> {
            self.0.review_attempt(h, s)
        }
        fn fix(&mut self, h: &str, s: &str, r: &str) -> Result<Fix, String> {
            self.0.fix(h, s, r)
        }
        fn push(&mut self, h: &str, s: &str, r: &str) -> Result<Push, String> {
            self.0.push(h, s, r)
        }
        fn ci_class(&mut self, h: &str, p: u64) -> Result<CiClass, String> {
            self.0.ci_class(h, p)
        }
        fn handover(&mut self, h: &str, p: u64, evidence: &LandingCi) -> Result<Handover, String> {
            self.0.handover(h, p, evidence)
        }
    }
    let mut runner = Runner::new(inputs(), Limits::default());
    let mut sink = Rows::default();
    let outcome = runner.run(&mut Blank(actions), &mut sink, &mut tick());
    assert!(matches!(
        outcome,
        Outcome::Invalid {
            step: "fast_checks",
            step_index: 3,
            ..
        }
    ));
    assert_eq!(runner.steps().rows.len(), 3);
    assert_eq!(sink.0, vec![1, 2, 3]);
}

#[test]
fn a_recorded_prefix_resumes_without_repeating_its_steps() {
    let mut first = Script::new(&[Verdict::RequestChanges, Verdict::Accept]);
    first.fail.push_back(("push", "network"));
    first.fail.push_back(("push", "network"));
    let mut runner = Runner::new(inputs(), Limits::default());
    let outcome = runner.run(&mut first, &mut Rows::default(), &mut tick());
    assert!(matches!(outcome, Outcome::Failed { step: "push", .. }));
    let saved = serde_json::to_value(runner.steps()).unwrap();
    let prefix: BatchSteps = serde_json::from_value(saved).unwrap();
    let before = prefix.rows.len();
    let mut resumed = Runner::resume(inputs(), Limits::default(), prefix).unwrap();
    let mut second = Script::new(&[]);
    let outcome = resumed.run(&mut second, &mut Rows::default(), &mut tick());
    assert!(matches!(outcome, Outcome::Queued { .. }));
    assert_eq!(second.calls, ["push", "ci_class", "handover"]);
    assert_eq!(
        resumed.steps().rows[before].stage.attempt,
        3,
        "the two failed pushes of the prefix count"
    );
    resumed.steps().validate().unwrap();
}

#[test]
/// A wait does not consume an attempt or reopen the writer's turn.
fn a_waiting_review_resumes_on_the_saved_head() {
    let mut runner = Runner::new(inputs(), Limits::default());
    let mut first = Script::new(&[]);
    first.review_wait = Some("no free reader".into());
    let out = runner.run(&mut first, &mut Rows::default(), &mut tick());
    assert_eq!(
        out,
        Outcome::Waiting {
            head: HEAD.into(),
            reason: "no free reader".into()
        }
    );
    assert_eq!(
        names(&runner),
        ["claim", "worktree", "write", "fast_checks"]
    );
    let checkpoint = serde_json::to_vec(runner.steps()).unwrap();
    let mut resumed = Runner::resume(
        inputs(),
        Limits::default(),
        serde_json::from_slice(&checkpoint).unwrap(),
    )
    .unwrap();
    let mut second = Script::new(&[]);
    let out = resumed.run(&mut second, &mut Rows::default(), &mut tick());
    assert!(matches!(out, Outcome::Queued { .. }));
    assert_eq!(second.calls, ["review", "push", "ci_class", "handover"]);
    assert_eq!(resumed.steps().rows[4].stage.attempt, 1);
    assert!(matches!(&resumed.steps().rows[4].step, Step::Review { head, .. } if head == HEAD));
}

#[test]
fn resume_refuses_the_steps_of_another_batch() {
    let steps = BatchSteps {
        version: pg_worker_core::batch_steps::VERSION,
        repo: "demo/repo".into(),
        batch_key: "other".into(),
        rows: vec![],
    };
    assert!(Runner::resume(inputs(), Limits::default(), steps).is_err());
}

#[test]
fn journal_rows_cover_the_keeper_stages_with_a_unique_attempt() {
    struct Journal {
        log: StepLog,
        rows: Vec<serde_json::Value>,
    }
    impl StageSink for Journal {
        fn record(&mut self, steps: &BatchSteps) -> Result<(), String> {
            self.log.record_and_deliver(steps, |row| {
                self.rows.push(row.clone());
                Ok(())
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let mut journal = Journal {
        log: StepLog {
            path: dir.path().join("steps.json"),
            journal_repo: Some("demo/repo".into()),
            item_keys: vec!["demo:ITEM".into()],
            base: BASE.into(),
        },
        rows: Vec::new(),
    };
    let mut actions = Script::new(&[Verdict::RequestChanges, Verdict::Accept]);
    let mut runner = Runner::new(inputs(), Limits::default());
    let outcome = runner.run(&mut actions, &mut journal, &mut tick());
    assert!(matches!(outcome, Outcome::Queued { .. }));
    let checkpoint: BatchSteps =
        serde_json::from_slice(&std::fs::read(&journal.log.path).unwrap()).unwrap();
    assert!(matches!(
        checkpoint.rows.last().unwrap().step,
        Step::Handover { .. }
    ));
    let journal = journal.rows;
    let stages: Vec<_> = journal
        .iter()
        .map(|row| row["stage"].as_str().unwrap())
        .collect();
    assert_eq!(
        stages,
        [
            "claim",
            "worktree",
            "write",
            "fast_checks",
            "review",
            "fix",
            "fast_checks",
            "review",
            "push",
            "ci_class"
        ]
    );
    assert_eq!(journal[0]["head"], BASE);
    assert_eq!(journal[1]["head"], BASE);
    assert_eq!(journal[9]["head"], FIXED);
    let attempts: Vec<_> = journal
        .iter()
        .map(|row| row["attempt"].as_u64().unwrap())
        .collect();
    assert_eq!(attempts, (1..=10).collect::<Vec<_>>());
    assert_eq!(journal[5]["head"], FIXED);
}

#[test]
fn the_step_log_holds_the_whole_list_after_every_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("steps.json");
    let mut log = StepLog {
        path: path.clone(),
        journal_repo: None,
        item_keys: vec!["demo:ITEM".into()],
        base: BASE.into(),
    };
    let mut runner = Runner::new(inputs(), Limits::default());
    runner.run(&mut Script::new(&[]), &mut log, &mut tick());
    let saved: BatchSteps = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved.rows.len(), runner.steps().rows.len());
    saved.validate().unwrap();
    assert!(!path.with_extension("tmp").exists());
}

#[derive(Default)]
struct Fake {
    log: Vec<String>,
    fail_on: Option<&'static str>,
    branch_at: String,
}

impl CommandRunner for Fake {
    fn run(&mut self, _: &Path, argv: &[String]) -> Result<String, String> {
        self.log.push(argv.join(" "));
        if self
            .fail_on
            .is_some_and(|word| argv.iter().any(|arg| arg == word))
        {
            return Err("boom".into());
        }
        match argv[..argv.len().min(3)].join(" ").as_str() {
            "git rev-parse refs/heads/lane/x" => Ok(format!("{}\n", self.branch_at)),
            "git remote get-url" => Ok("fixture-origin\n".into()),
            _ => Ok(String::new()),
        }
    }
}

/// Shell steps over a real git directory, so the stamp path is the one the review gate reads.
fn shell(dir: &Path, fake: Fake) -> ShellSteps<Fake> {
    let worktree_dir = dir.join("wt");
    std::fs::create_dir_all(&worktree_dir).unwrap();
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&worktree_dir)
        .status()
        .unwrap();
    assert!(init.success());
    let config = ShellConfig {
        repo_dir: dir.join("repo"),
        worktree_dir,
        branch: "lane/x".into(),
    };
    ShellSteps {
        config,
        runner: fake,
    }
}

fn stamp_of(steps: &ShellSteps<Fake>, head: &str) -> std::path::PathBuf {
    pg_worker_core::worktree::fast_check_stamp(&steps.config.worktree_dir, head).unwrap()
}

/// The shell adapter requests the lane worktree and the lab draft targets that lane.
#[test]
fn shell_steps_create_the_worktree_and_the_lab_draft_targets_its_branch() {
    let dir = tempfile::tempdir().unwrap();
    let mut steps = shell(dir.path(), Fake::default());
    let created = steps.worktree(BASE).unwrap();
    assert_eq!(created.worktree, dir.path().join("wt").to_string_lossy());
    assert!(steps
        .runner
        .log
        .iter()
        .any(|line| line.starts_with("git worktree add -b lane/x ")));
    let mut forge = Vec::new();
    let pr = draft_pr(
        &steps.config.branch,
        Some("main"),
        "fixture",
        "checked",
        |argv| {
            forge.push(argv.join(" "));
            match &argv[2..] {
                [verb, ..] if verb == "view" && forge.len() == 3 => Ok("42\n".into()),
                [verb, ..] if verb == "view" => Err("no pull request".into()),
                [verb, ..] if verb == "create" => Ok(String::new()),
                _ => panic!("{argv:?}"),
            }
        },
    )
    .unwrap();
    assert!(
        forge[1].contains("pr create --draft --head lane/x"),
        "{forge:?}"
    );
    assert_eq!(pr, 42);
}

#[test]
fn a_missing_stamp_blocks_the_push() {
    let dir = tempfile::tempdir().unwrap();
    let mut red = shell(dir.path(), Fake::default());
    let stamp = stamp_of(&red, HEAD);
    assert!(!stamp.exists());
    let err = red
        .publish(HEAD, &stamp.to_string_lossy(), || {
            panic!("red checks cannot reach publication")
        })
        .unwrap_err();
    assert!(err.contains("no fast-checks stamp"));
    assert!(red.runner.log.iter().all(|line| !line.contains("push")));
}

#[test]
fn lane_publication_ignores_inherited_push_follow_tags() {
    use pg_worker_core::{fast_check_stamp, git_test_support};

    #[derive(Default)]
    struct Git {
        pushes: Vec<Vec<String>>,
    }
    impl CommandRunner for Git {
        fn run(&mut self, dir: &Path, argv: &[String]) -> Result<String, String> {
            if argv.iter().any(|arg| arg == "push") {
                self.pushes.push(argv.to_vec());
            }
            let output = git_test_support::command(dir)
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "push.followTags")
                .env("GIT_CONFIG_VALUE_0", "true")
                .args(&argv[1..])
                .output()
                .unwrap();
            if output.status.success() {
                Ok(String::from_utf8(output.stdout).unwrap())
            } else {
                Err(String::from_utf8_lossy(&output.stderr).into_owned())
            }
        }
    }

    let root = tempfile::tempdir().unwrap();
    let checkout = git_test_support::main_checkout();
    let git = |dir: &Path, args: &[&str]| pg_worker_core::git::git(dir, args).unwrap();
    let run = |dir: &Path, args: &[&str]| {
        let output = git_test_support::command(dir).args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    run(root.path(), &["init", "--bare", "-q"]);
    let remote = root.path().to_str().unwrap();
    let dir = checkout.path();
    run(dir, &["remote", "add", "origin", remote]);
    run(dir, &["tag", "-a", "fixture-tag", "-m", "fixture"]);
    let head = git(dir, &["rev-parse", "HEAD"]);
    let stamp = fast_check_stamp::publish(
        dir,
        &head,
        &[fast_check_stamp::Check {
            label: "fixture".into(),
            rc: 0,
            seconds: 0.0,
        }],
    )
    .unwrap();
    assert_eq!(
        stamp,
        pg_worker_core::worktree::fast_check_stamp(dir, &head).unwrap()
    );
    assert!(stamp.is_file());
    let mut steps = ShellSteps {
        config: ShellConfig {
            repo_dir: dir.into(),
            worktree_dir: dir.into(),
            branch: "lane/x".into(),
        },
        runner: Git::default(),
    };
    steps
        .publish(&head, stamp.to_str().unwrap(), || Ok(()))
        .unwrap();
    assert_eq!(git(root.path(), &["rev-parse", "refs/heads/lane/x"]), head);
    assert!(git(root.path(), &["tag", "--list"]).is_empty());
    let designated = fast_check_stamp::receipt_ref_for("lane/x");
    let oid = git(
        dir,
        &["rev-parse", &fast_check_stamp::local_receipt_ref(&head)],
    );
    assert_eq!(
        steps.runner.pushes.iter().map(|args| args.join(" ")).collect::<Vec<_>>(),
        [format!("git --no-replace-objects push --atomic --no-follow-tags --force-with-lease={designated}: origin {head}:refs/heads/lane/x {oid}:{designated}")]
    );
    fast_check_stamp::notes_commit_green(root.path(), &designated, Some(&head)).unwrap();

    // The same inherited setting publishes the tag when Git gets no override.
    let control: Vec<_> = ["git", "push", "origin", "HEAD:refs/heads/lane/control"]
        .map(str::to_owned)
        .into();
    steps.runner.run(dir, &control).unwrap();
    assert_eq!(git(root.path(), &["tag", "--list"]), "fixture-tag");
}

#[test]
fn a_failed_worktree_add_is_cleaned_so_the_retry_starts_clean() {
    let dir = tempfile::tempdir().unwrap();
    let mut steps = shell(
        dir.path(),
        Fake {
            fail_on: Some("add"),
            branch_at: BASE.into(),
            ..Fake::default()
        },
    );
    assert_eq!(steps.worktree(BASE).unwrap_err(), "boom");
    let log = steps.runner.log.join("\n");
    assert!(log.contains("git worktree remove --force"));
    assert!(
        log.contains("git branch -D lane/x"),
        "a branch still at the base is dropped"
    );
    // A branch that moved on holds work and is kept.
    let mut moved = shell(
        dir.path(),
        Fake {
            fail_on: Some("add"),
            branch_at: HEAD.into(),
            ..Fake::default()
        },
    );
    moved.worktree(BASE).unwrap_err();
    assert!(!moved.runner.log.join("\n").contains("branch -D"));
}

struct Unsaved;

impl StageSink for Unsaved {
    fn record(&mut self, _: &BatchSteps) -> Result<(), String> {
        Err("disk full".into())
    }
}

#[test]
fn a_list_that_cannot_be_saved_stops_the_run() {
    let mut actions = Script::new(&[]);
    let mut runner = Runner::new(inputs(), Limits::default());
    let outcome = runner.run(&mut actions, &mut Unsaved, &mut tick());
    assert_eq!(
        outcome,
        Outcome::NotSaved {
            step_index: 0,
            reason: "disk full".into()
        }
    );
    assert_eq!(actions.calls, ["claim"], "no step runs after a save failed");
}

#[test]
fn journal_rows_are_written_per_item_key() {
    let mut runner = Runner::new(inputs(), Limits::default());
    runner.run(&mut Script::new(&[]), &mut Rows::default(), &mut tick());
    let row = &runner.steps().rows[2];
    let journal = journal_row("demo/repo", "demo:ITEM", BASE, 3, row);
    assert_eq!(journal["batch_key"], "demo:ITEM");
}

#[test]
fn a_restart_in_each_step_goes_on_there() {
    let mut complete = Runner::new(inputs(), Limits::default());
    let mut actions = Script::new(&[Verdict::RequestChanges, Verdict::Accept]);
    let outcome = complete.run(&mut actions, &mut Rows::default(), &mut tick());
    for split in 0..=actions.calls.len() {
        let mut saved = serde_json::to_value(complete.steps()).unwrap();
        saved["rows"].as_array_mut().unwrap().truncate(split);
        let prefix = serde_json::from_value(saved).unwrap();
        let mut resumed = Runner::resume(inputs(), Limits::default(), prefix).unwrap();
        let mut fresh = Script::new(&[Verdict::RequestChanges, Verdict::Accept]);
        for call in &actions.calls[..split] {
            match *call {
                "review" => {
                    fresh.verdicts.pop_front();
                }
                "fix" => {
                    fresh.fixes += 1;
                }
                _ => {}
            }
        }
        assert_eq!(
            resumed.run(&mut fresh, &mut Rows::default(), &mut tick()),
            outcome,
            "{split}"
        );
        assert_eq!(fresh.calls, actions.calls[split..]);
    }
}
