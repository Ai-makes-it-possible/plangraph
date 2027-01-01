use super::{
    forge::Forge, save_exact, vote::bound_vote, Handoff, LandingAuthority, NativeBatchLanding,
    Publication, Scope,
};
use crate::step_runner_shell::CommandRunner;
use pg_worker_core::{
    batch_steps::{CiClass, Classification},
    run::chain_record::{self, Admission, Common, Item, Receipt, Seat, Vote},
};
use serde_json::{json, Value};
use std::path::Path;

#[path = "native_batch_landing_legacy_tests.rs"]
mod legacy;

struct FakeForge {
    pull: Value,
    workflow: Value,
    checks: Value,
    jobs: Value,
    creates: usize,
    visible: bool,
    lose_reply: bool,
    extra_page: Option<Value>,
}

impl CommandRunner for FakeForge {
    /// Answer only the explicitly supported synthetic forge requests.
    fn run(&mut self, _: &Path, args: &[String]) -> Result<String, String> {
        let args: Vec<_> = args.iter().map(String::as_str).collect();
        match args.as_slice() {
            ["gh", "api", "--method", "GET", "--paginate", "repos/demo/repo/pulls", "-f", "head=demo:lane/fixture", "-f", "state=all", "-f", "per_page=100"] =>
            {
                let mut page = if self.visible {
                    json!([self.pull])
                } else {
                    json!([])
                }
                .to_string();
                if let Some(extra) = &self.extra_page {
                    page.push_str(&extra.to_string());
                }
                Ok(page)
            }
            ["gh", "api", "repos/demo/repo/pulls/7"] => Ok(self.pull.to_string()),
            ["gh", "api", "repos/demo/repo/git/ref/heads/lane/fixture"] => Ok(
                json!({"ref":"refs/heads/lane/fixture","object":{"type":"commit",
                    "sha":self.pull["head"]["sha"]}})
                .to_string(),
            ),
            ["gh", "pr", "create", "--repo", "demo/repo", "--base", "main", "--head", "lane/fixture", "--title", "fixture", "--body", body] =>
            {
                self.creates += 1;
                self.pull["body"] = json!(body);
                if self.lose_reply {
                    Err("lost reply".into())
                } else {
                    Ok(String::new())
                }
            }
            ["gh", "api", "repos/demo/repo/actions/runs/19"] => Ok(self.workflow.to_string()),
            ["gh", "api", "--paginate", "repos/demo/repo/actions/runs/19/attempts/2/jobs?per_page=100"] => {
                Ok(self.jobs.to_string())
            }
            ["gh", "pr", "checks", "7", "--repo", "demo/repo", "--required", "--json", "bucket,link"] => {
                Ok(self.checks.to_string())
            }
            _ => panic!("unexpected synthetic forge request {args:?}"),
        }
    }
}

/// Create an exact publication and current CI observations without opening a repository.
fn fixture() -> (Publication, FakeForge) {
    let head = "2".repeat(40);
    let vote = Common {
        schema: chain_record::SCHEMA,
        batch_id: "fixture".into(),
        writer_run_id: "run-fixture".into(),
        repository: "demo/repo".into(),
        items: vec![Item {
            key: "demo:ONE".into(),
            revision: "r1".into(),
        }],
        time: chrono::Utc::now(),
        attempt: 1,
        state: "accepted".into(),
        reason: None,
    };
    let publication = Publication {
        vote,
        branch: "lane/fixture".into(),
        head: head.clone(),
        body: "Plan-Item: demo:ONE\nReview-Run: demo:ONE run-review ".to_owned() + &head,
    };
    let pull = json!({"number":7,"draft":false,"state":"open","body":publication.body,
        "base":{"ref":"main","repo":{"full_name":"demo/repo"}},
        "head":{"ref":"lane/fixture","sha":head,"repo":{"full_name":"demo/repo"}}});
    let workflow = json!({"id":19,"run_attempt":2,"head_sha":head,"head_branch":"lane/fixture",
        "head_repository":{"full_name":"demo/repo"},"repository":{"full_name":"demo/repo"},
        "status":"completed","conclusion":"success","event":"pull_request",
        "pull_requests":[{"number":7}]});
    let forge = FakeForge {
        pull,
        workflow,
        checks: json!([{"bucket":"pass","link":"https://example.invalid/demo/repo/actions/runs/19/job/4"}]),
        jobs: json!({"jobs":[{"id":4,"run_id":19,"run_attempt":2,"head_sha":head,
            "status":"completed","conclusion":"success"}]}),
        creates: 0,
        visible: false,
        lose_reply: true,
        extra_page: None,
    };
    (publication, forge)
}

/// Seed a disposable run with the same typed receipts that the production producers own.
fn seed(state: &Path, publication: &Publication) {
    pg_worker_core::run::lifecycle::publish(
        state,
        &state.join("runs/run-fixture/record.json"),
        &json!({"run_id":"run-fixture","status":"running"}),
    )
    .unwrap();
    let mut common = publication.vote.clone();
    common.state = "admitted".into();
    let admission = Receipt {
        common,
        detail: Admission {
            claimant: "fixture-holder".into(),
            epochs: [("demo:ONE".into(), 7)].into(),
            launch_claimed: Some(["demo:ONE".into()].into()),
            run_bound: true,
            implicit_launch: None,
            computer: "fixture".into(),
            branch: "refs/heads/lane/fixture".into(),
            base_commit: "1".repeat(40),
            reserved_head: None,
        },
    };
    save_exact(state, &admission).unwrap();
    let vote = Vote {
        head: publication.head.clone(),
        basis: basis(publication),
        waiting: Vec::new(),
        seats: vec![Seat {
            computer: "fixture".into(),
            run_id: "run-review".into(),
            served_family: "fixture-reader".into(),
            from: "1".repeat(40),
            through: publication.head.clone(),
            verdict: "ACCEPT".into(),
            high: 0,
            med: 0,
            low: 0,
            guarded_paths: String::new(),
        }],
        summary: None,
    };
    save_exact(
        state,
        &Receipt {
            common: publication.vote.clone(),
            detail: vote,
        },
    )
    .unwrap();
}

/// Build the synthetic writer's saved review basis.
fn basis(publication: &Publication) -> Value {
    json!({"head":publication.head,"base":"1".repeat(40),"diff_base":"1".repeat(40),"mode":"current"})
}

/// Open the isolated component with the runner's checked fixture scope.
fn open(state: &Path, publication: &Publication) -> Result<NativeBatchLanding, String> {
    NativeBatchLanding::open(
        state,
        &Scope {
            run: "run-fixture",
            repo: "demo/repo",
            branch: "lane/fixture",
            head: &publication.head,
            read: &publication.head,
            root: Path::new("."),
            basis: &basis(publication),
            trailers: &["Plan-Item: demo:ONE"],
        },
    )
}

/// Synthetic verdicts on the three facts a publication needs.
struct FixtureAuthority {
    review: bool,
    proof: bool,
    tests: bool,
}

impl FixtureAuthority {
    fn new(review: bool) -> Self {
        Self {
            review,
            proof: true,
            tests: true,
        }
    }
}

impl LandingAuthority for FixtureAuthority {
    /// Check the admitted run identity without making a Keeper call.
    fn confirm_claim(&mut self, admission: &Receipt<Admission>) -> Result<(), String> {
        assert!(admission.detail.run_bound);
        assert_eq!(admission.common.writer_run_id, "run-fixture");
        Ok(())
    }

    /// Supply an explicit synthetic witness decision for the counted vote.
    fn confirm_independent_vote(&mut self, vote: &Receipt<Vote>) -> Result<(), String> {
        assert_eq!(vote.detail.seats[0].run_id, "run-review");
        if self.review {
            Ok(())
        } else {
            Err("fixture independence refused".into())
        }
    }

    fn confirm_proof(&mut self, _: &Receipt<Admission>, _: &str) -> Result<(), String> {
        self.proof
            .then_some(())
            .ok_or_else(|| "fixture proof file incomplete".into())
    }

    fn confirm_tests(&mut self, _: &str) -> Result<(), String> {
        self.tests
            .then_some(())
            .ok_or_else(|| "fixture tests not green".into())
    }
}

/// A pull request is opened only with proof, review and tests; each gap has its own reason.
#[test]
fn native_batch_landing_creates_nothing_without_proof_review_and_tests() {
    for (review, proof, tests, named) in [
        (
            true,
            false,
            true,
            "done-point proof: fixture proof file incomplete",
        ),
        (
            false,
            true,
            true,
            "independent review: fixture independence refused",
        ),
        (true, true, false, "green tests: fixture tests not green"),
    ] {
        let (publication, mut runner) = fixture();
        let root = tempfile::tempdir().unwrap();
        seed(root.path(), &publication);
        let action = open(root.path(), &publication).unwrap();
        let mut authority = FixtureAuthority {
            review,
            proof,
            tests,
        };
        let refused = action
            .publish_ready(root.path(), &mut runner, &mut authority)
            .unwrap_err();
        assert!(refused.contains(named), "{refused}");
        assert_eq!(runner.creates, 0);
    }
    let (publication, mut runner) = fixture();
    let root = tempfile::tempdir().unwrap();
    seed(root.path(), &publication);
    let action = open(root.path(), &publication).unwrap();
    let mut none = FixtureAuthority {
        review: false,
        proof: false,
        tests: false,
    };
    let refused = action
        .publish_ready(root.path(), &mut runner, &mut none)
        .unwrap_err();
    for named in ["done-point proof", "independent review", "green tests"] {
        assert!(refused.contains(named), "{refused}");
    }
    assert_eq!(runner.creates, 0);
}

/// A publication that only names a part of its item is outside the admitted trailers.
#[test]
fn native_batch_landing_refuses_a_part_trailer() {
    let (publication, _) = fixture();
    let root = tempfile::tempdir().unwrap();
    seed(root.path(), &publication);
    let refused = NativeBatchLanding::open(
        root.path(),
        &Scope {
            run: "run-fixture",
            repo: "demo/repo",
            branch: "lane/fixture",
            head: &publication.head,
            read: &publication.head,
            root: Path::new("."),
            basis: &basis(&publication),
            trailers: &["Plan-Item-Part: demo:ONE"],
        },
    );
    assert!(refused.is_err());
}

/// An unanswered create is reconciled by observation, including across an empty listing.
#[test]
fn native_batch_landing_replays_ambiguous_publication_once() {
    let (publication, mut runner) = fixture();
    let root = tempfile::tempdir().unwrap();
    seed(root.path(), &publication);
    let first = open(root.path(), &publication).unwrap();
    let opened = first.publish_ready(root.path(), &mut runner, &mut FixtureAuthority::new(true));
    assert!(opened.unwrap_err().contains("lost reply"));
    drop(first);
    let second = open(root.path(), &publication).unwrap();
    let pending = second.ready().unwrap().unwrap().detail;
    assert_eq!(pending.pr, None);
    assert!(second
        .publish_ready(root.path(), &mut runner, &mut FixtureAuthority::new(true))
        .is_err());
    runner.visible = true;
    assert_eq!(
        second
            .publish_ready(root.path(), &mut runner, &mut FixtureAuthority::new(true))
            .unwrap()
            .pr,
        7
    );
    assert_eq!(runner.creates, 1);
}

/// An unreadable or ambiguous listing and a contradictory PR cannot trigger creation.
#[test]
fn native_batch_landing_refuses_ambiguous_or_foreign_pr() {
    let (publication, mut runner) = fixture();
    runner.visible = true;
    let find = |runner: &mut FakeForge| {
        Forge::new(runner, Path::new("."), &publication)
            .ready(false, || panic!("unsafe pull request creation"))
    };
    runner.extra_page = Some(json!([{"number":8,"state":"open","head":{"sha":publication.head}}]));
    assert!(find(&mut runner).unwrap_err().contains("ambiguous"));
    runner.extra_page = Some(json!({"broken":true}));
    assert!(find(&mut runner).is_err());
    runner.extra_page = None;
    for (field, wrong) in [
        ("/head/ref", json!("lane/another")),
        ("/head/repo/full_name", json!("demo/another")),
        ("/base/ref", json!("other")),
        ("/base/repo/full_name", json!("demo/another")),
        ("/draft", json!(true)),
        ("/state", json!("closed")),
        (
            "/body",
            json!(format!("{}\nPlan-Item: demo:OTHER", publication.body)),
        ),
    ] {
        let saved = std::mem::replace(runner.pull.pointer_mut(field).unwrap(), wrong);
        assert!(find(&mut runner).is_err(), "{field}");
        *runner.pull.pointer_mut(field).unwrap() = saved;
    }
    assert_eq!(runner.creates, 0);
}

/// Exact PR, workflow attempt and current required checks all have to agree.
#[test]
fn native_batch_landing_checks_exact_pr_and_current_ci() {
    let (publication, mut runner) = fixture();
    let green = CiClass {
        classification: Classification::Green,
        run: 19,
        attempt: 2,
    };
    let verify =
        |runner: &mut FakeForge| Forge::new(runner, Path::new("."), &publication).ci(7, &green);
    assert!(verify(&mut runner).is_ok());
    for (field, wrong) in [
        ("head_sha", json!("3".repeat(40))),
        ("run_attempt", json!(3)),
        ("status", json!("in_progress")),
        ("conclusion", json!("failure")),
        ("pull_requests", json!([{"number":8}])),
    ] {
        let saved = std::mem::replace(&mut runner.workflow[field], wrong);
        assert!(verify(&mut runner).is_err(), "{field}");
        runner.workflow[field] = saved;
    }
    let valid_checks = runner.checks.clone();
    for checks in [
        json!([]),
        json!([{"bucket":"pending"}]),
        json!([{"bucket":"fail"}]),
        json!([{"bucket":"pass","link":"https://example.invalid/demo/repo/actions/runs/20/job/4"}]),
    ] {
        runner.checks = checks;
        assert!(verify(&mut runner).is_err());
    }
    runner.checks = valid_checks;
    runner.jobs["jobs"][0]["run_attempt"] = json!(1);
    assert!(verify(&mut runner).is_err());
    runner.jobs["jobs"][0]["run_attempt"] = json!(2);
    let red = CiClass {
        classification: Classification::Red,
        run: 19,
        attempt: 2,
    };
    runner.workflow["conclusion"] = json!("failure");
    assert!(Forge::new(&mut runner, Path::new("."), &publication)
        .ci(7, &red)
        .is_ok());
    assert!(Handoff::bind(publication.clone(), 7, &red, None).is_err());
    runner.workflow["conclusion"] = json!("success");
    runner.pull["head"]["sha"] = json!("3".repeat(40));
    assert!(verify(&mut runner).is_err());
}

/// A writer record cannot fill in an absent vote or repair a stale vote's binding.
#[test]
fn native_batch_landing_requires_exact_accepted_vote() {
    let (publication, mut runner) = fixture();
    let root = tempfile::tempdir().unwrap();
    seed(root.path(), &publication);
    let action = open(root.path(), &publication).unwrap();
    assert!(action
        .publish_ready(root.path(), &mut runner, &mut FixtureAuthority::new(false))
        .is_err());
    assert_eq!(runner.creates, 0);
    let mut replaced = chain_record::read::<Vote>(root.path(), "run-fixture")
        .unwrap()
        .unwrap();
    replaced.common.attempt += 1;
    replaced.common.state = "waiting".into();
    replaced.common.reason = Some("fixture vote revoked".into());
    save_exact(root.path(), &replaced).unwrap();
    assert!(action
        .publish_ready(root.path(), &mut runner, &mut FixtureAuthority::new(true))
        .is_err());
    assert!(open(root.path(), &publication).is_err());
    assert_eq!(runner.creates, 0);
    let basis = basis(&publication);
    let admission = &publication.vote;
    let check = |vote| bound_vote(vote, admission, &basis, &publication.head);
    assert!(check(None).is_err());
    let original = Receipt {
        common: admission.clone(),
        detail: Vote {
            head: publication.head.clone(),
            basis: basis.clone(),
            seats: vec![],
            waiting: vec![],
            summary: None,
        },
    };
    assert!(check(Some(original.clone())).is_ok());
    for (field, wrong) in [
        ("head", json!("3".repeat(40))),
        ("basis", json!({})),
        ("state", json!("waiting")),
        ("writer_run_id", json!("another")),
        ("repository", json!("demo/another")),
        ("batch_id", json!("another")),
        (
            "time",
            json!(admission.time - chrono::TimeDelta::seconds(1)),
        ),
        ("items", json!([{"key":"demo:ONE","revision":"r2"}])),
    ] {
        let mut changed = serde_json::to_value(&original).unwrap();
        changed[field] = wrong;
        assert!(
            check(Some(serde_json::from_value(changed).unwrap())).is_err(),
            "{field}"
        );
    }
}

/// A vote on the read commit stands for a head that only adds `done.d/` files, and for no other.
#[test]
fn native_batch_landing_carries_a_vote_over_proof_files_only() {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = pg_worker_core::git_test_support::command(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    git(&["init", "-q"]);
    std::fs::write(repo.path().join("a.rs"), "fn a() {}\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "read"]);
    let read = git(&["rev-parse", "HEAD"]);
    std::fs::create_dir_all(repo.path().join("done.d/demo")).unwrap();
    std::fs::write(
        repo.path().join("done.d/demo/ONE.toml"),
        "item = \"demo:ONE\"\n",
    )
    .unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "proof"]);
    let proof = git(&["rev-parse", "HEAD"]);
    std::fs::write(repo.path().join("a.rs"), "fn b() {}\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "code"]);
    let code = git(&["rev-parse", "HEAD"]);

    let (mut publication, _) = fixture();
    publication.head = read.clone();
    let root = tempfile::tempdir().unwrap();
    seed(root.path(), &publication);
    let open_at = |head: &str| {
        NativeBatchLanding::open(
            root.path(),
            &Scope {
                run: "run-fixture",
                repo: "demo/repo",
                branch: "lane/fixture",
                head,
                read: &read,
                root: repo.path(),
                basis: &basis(&publication),
                trailers: &["Plan-Item: demo:ONE"],
            },
        )
    };
    assert_eq!(open_at(&proof).unwrap().publication.head, proof);
    assert!(open_at(&read).is_ok());
    let refused = open_at(&code).err().unwrap();
    assert!(refused.contains("a.rs"), "{refused}");
}
