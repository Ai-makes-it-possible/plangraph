use super::*;
use std::process::Command;
use std::sync::Arc;

const SLUG: &str = "owner/name";
const HEAD: &str = "1111111111111111111111111111111111111111";
const BASE: &str = "2222222222222222222222222222222222222222";

/// Recorded answers by endpoint; an endpoint without one fails like a broken query.
#[derive(Clone, Default)]
struct Recorded(Arc<BTreeMap<String, Value>>);

impl Recorded {
    fn answer(&self, endpoint: &str) -> Result<Value, String> {
        self.0
            .get(endpoint)
            .cloned()
            .ok_or_else(|| format!("no answer for {endpoint}"))
    }
}

impl Github for Recorded {
    fn pages(&mut self, endpoint: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        Ok(self.answer(endpoint)?.as_array().unwrap().clone())
    }
    fn page(&mut self, endpoint: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
        self.pages(endpoint, field)
    }
    fn value(&mut self, endpoint: &str) -> Result<Value, String> {
        self.answer(endpoint)
    }
    fn graphql(&mut self, _: &str, variables: &[(&str, &str)]) -> Result<Value, String> {
        assert_eq!(variables, [("owner", "owner"), ("name", "name")]);
        self.answer("graphql")
    }
    fn log(&mut self, _: u64) -> Result<String, String> {
        Err("unused".into())
    }
    fn rerun(&mut self, _: u64) -> Result<(), String> {
        Err("unused".into())
    }
}

fn pull(number: u64, head: &str) -> Value {
    json!({"number":number,"title":"A change","html_url":format!("https://example.invalid/{number}"),
        "user":{"login":"writer"},"draft":false,"head":{"sha":head,"ref":"codex/batch-x"},
        "base":{"ref":"main","sha":BASE},"created_at":"2026-12-01T00:00:00Z",
        "updated_at":"2026-12-02T00:00:00Z","body":""})
}

fn queue(entries: Value) -> Value {
    json!({"data":{"repository":{"mergeQueue":{"entries":{"nodes":entries}}}}})
}

fn check(id: u64, name: &str, status: &str, conclusion: Value) -> Value {
    json!({"id":id,"name":name,"status":status,"conclusion":conclusion})
}

/// A pull request with green checks, mergeable, outside the queue.
struct World {
    home: tempfile::TempDir,
    pulls: Vec<Value>,
    answers: BTreeMap<String, Value>,
}

impl World {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join(".local/state/plangraph/runs")).unwrap();
        let mut world = Self {
            home,
            pulls: vec![],
            answers: BTreeMap::new(),
        };
        world.set("graphql", queue(json!([])));
        world.open(1, HEAD);
        world
    }
    fn set(&mut self, endpoint: &str, value: Value) {
        self.answers.insert(endpoint.into(), value);
    }
    fn open(&mut self, number: u64, head: &str) {
        self.pulls.push(pull(number, head));
        self.set(&format!("pulls/{number}"), json!({"mergeable":true}));
        self.set(
            &format!("pulls/{number}/commits?per_page=100"),
            json!([{"commit":{"message":"Change\n\nPlan-Item: plangraph:ITEM-ONE\n"}}]),
        );
        self.set(
            &format!("commits/{head}/check-runs?filter=latest&per_page=100"),
            json!([check(1, "ci-gate", "completed", json!("success"))]),
        );
        self.set(&format!("commits/{head}/statuses?per_page=100"), json!([]));
    }
    fn checks(&mut self, checks: Value) {
        self.set(
            &format!("commits/{HEAD}/check-runs?filter=latest&per_page=100"),
            checks,
        );
    }
    fn record(&self, run: &str, record: Value) {
        let dir = self
            .home
            .path()
            .join(".local/state/plangraph/runs")
            .join(run);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("record.json"), record.to_string()).unwrap();
    }
    fn accept(&self, head: &str) {
        self.record(
            &format!("run-{head}"),
            json!({"repo":SLUG,"reviews":[{"head":head,"verdict":"ACCEPT","head_acceptance":
                {"head":head,"seat_runs":["run-seat"],"accepted_at":1}}]}),
        );
    }
    fn rows(&self) -> Vec<Value> {
        let mut answers = self.answers.clone();
        answers.insert("pulls?state=open&per_page=100".into(), json!(self.pulls));
        let recorded = Recorded(Arc::new(answers));
        let client = move || -> Box<dyn Github> { Box::new(recorded.clone()) };
        let env = Env::new();
        let store = Store {
            home: self.home.path(),
            repo: self.home.path(),
            env: &env,
        };
        collect(&client, SLUG, self.home.path(), |pulls| {
            store.read(SLUG, pulls)
        })
        .unwrap()
    }
    fn waits(&self) -> (String, Value) {
        let row = self.rows().remove(0);
        (
            row["waits_for"].as_str().unwrap().to_owned(),
            row["detail"].clone(),
        )
    }
}

fn expect(world: &World, code: &str, detail: Value) {
    assert_eq!(world.waits(), (code.to_owned(), detail));
}

#[test]
fn a_queued_pull_request_is_in_the_queue_at_its_place() {
    let mut world = World::new();
    world.set(
        "graphql",
        queue(json!([{"position":2,"pullRequest":{"number":1}}])),
    );
    expect(&world, "in_queue", json!("2"));
    assert_eq!(world.rows()[0]["queue_position"], 2);
    // The queue comes before every other reason.
    world.pulls[0]["draft"] = json!(true);
    world.checks(json!([check(1, "ci-gate", "completed", json!("failure"))]));
    expect(&world, "in_queue", json!("2"));
}

#[test]
fn a_draft_is_a_draft_even_with_a_conflict() {
    let mut world = World::new();
    world.pulls[0]["draft"] = json!(true);
    world.set("pulls/1", json!({"mergeable":false}));
    expect(&world, "draft", Value::Null);
}

#[test]
fn an_unmergeable_head_is_a_conflict_before_its_failed_checks() {
    let mut world = World::new();
    world.set("pulls/1", json!({"mergeable":false}));
    world.checks(json!([check(1, "ci-gate", "completed", json!("failure"))]));
    expect(&world, "conflict", Value::Null);
}

#[test]
fn failed_checks_are_named_at_most_five_and_the_newest_report_decides() {
    let mut world = World::new();
    let mut checks: Vec<_> = ["a", "b", "c", "d", "e", "f"]
        .into_iter()
        .map(|name| check(2, name, "completed", json!("timed_out")))
        .collect();
    checks.push(check(1, "rerun", "completed", json!("failure")));
    checks.push(check(3, "rerun", "completed", json!("success")));
    world.checks(json!(checks));
    expect(&world, "check_failed", json!("a, b, c, d, e"));
}

#[test]
fn a_failed_commit_status_is_a_failed_check() {
    let mut world = World::new();
    world.set(
        &format!("commits/{HEAD}/statuses?per_page=100"),
        json!([{"context":"review","state":"failure"},{"context":"review","state":"success"}]),
    );
    expect(&world, "check_failed", json!("review"));
}

#[test]
fn a_review_asking_for_changes_is_an_open_finding_with_its_count() {
    let world = World::new();
    world.record(
        "run-review",
        json!({"role":"review","head_sha":HEAD,"status":"completed","exit_code":0,
            "rendered_review_answer":
                "HIGH: a.rs:1 lost\nMED: a.rs:2 slow\nLOW: a.rs:3 name\nVERDICT: REQUEST_CHANGES"}),
    );
    expect(&world, "finding_open", json!("2"));
    // A later acceptance of the same head closes them.
    world.accept(HEAD);
    expect(&world, "decision_missing", Value::Null);
}

#[test]
fn a_recorded_round_without_a_seat_answer_has_an_unknown_count() {
    let world = World::new();
    world.record(
        "run-writer",
        json!({"reviews":[{"head":HEAD,"verdict":"REQUEST_CHANGES"}]}),
    );
    expect(&world, "finding_open", Value::Null);
}

#[test]
fn a_head_without_a_stored_review_is_missing_one_while_checks_run() {
    let mut world = World::new();
    world.checks(json!([check(1, "ci-gate", "in_progress", Value::Null)]));
    world.accept(BASE);
    expect(&world, "review_missing", Value::Null);
}

#[test]
fn an_accepted_head_waits_for_its_running_checks() {
    let mut world = World::new();
    world.accept(HEAD);
    world.checks(json!([
        check(1, "ci-gate", "queued", Value::Null),
        check(2, "lint", "completed", json!("skipped")),
    ]));
    expect(&world, "checks_running", json!("1 of 2"));
    world.checks(json!([]));
    expect(&world, "checks_running", json!("0 of 0"));
}

#[test]
fn a_green_accepted_head_waits_for_the_decision() {
    let world = World::new();
    world.accept(HEAD);
    expect(&world, "decision_missing", Value::Null);
    let row = world.rows().remove(0);
    assert_eq!(row["items"], json!(["plangraph:ITEM-ONE"]));
    assert_eq!(row["head"], HEAD);
    assert_eq!(row["base"], "main");
    assert_eq!(row["author"], "writer");
    assert_eq!(row["opened_at"], "2026-12-01T00:00:00Z");
    assert_eq!(row["queue_position"], Value::Null);
}

#[test]
fn a_stored_approval_of_the_head_counts_as_its_review() {
    let mut world = World::new();
    let repo = world.home.path().to_owned();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "-qm", "base", "--allow-empty"]);
    let base = git(&["rev-parse", "HEAD"]);
    git(&["commit", "-qm", "head", "--allow-empty"]);
    let head = git(&["rev-parse", "HEAD"]);
    world.pulls.clear();
    world.open(1, &head);
    world.pulls[0]["base"]["sha"] = json!(base);
    expect(&world, "review_missing", Value::Null);
    fs::create_dir_all(repo.join(".git/reviews")).unwrap();
    fs::write(
        repo.join(format!(".git/reviews/approval-{head}.txt")),
        format!(
            "BASE: {base}\nWRITER_FAMILIES: anthropic\nSEAT 1/1 verdict=PASS family=openai\nHEAD: {head}\nVERDICT: PASS\n"
        ),
    )
    .unwrap();
    expect(&world, "decision_missing", Value::Null);
}

#[test]
fn one_failed_query_leaves_only_its_pull_request_unknown() {
    let other = "3333333333333333333333333333333333333333";
    let mut world = World::new();
    world.open(2, other);
    world.accept(HEAD);
    world.accept(other);
    world.answers.remove(&format!(
        "commits/{other}/check-runs?filter=latest&per_page=100"
    ));
    let rows = world.rows();
    assert_eq!(rows[0]["waits_for"], "decision_missing");
    assert_eq!(rows[1]["waits_for"], "unknown");
    assert_eq!(rows[1]["detail"], "check runs");
    world.answers.remove("graphql");
    let rows = world.rows();
    assert_eq!(rows[0]["waits_for"], "unknown");
    assert_eq!(rows[0]["detail"], "merge queue");
}

#[test]
fn unreadable_review_records_leave_the_review_open() {
    let world = World::new();
    fs::remove_dir(world.home.path().join(".local/state/plangraph/runs")).unwrap();
    expect(&world, "unknown", json!("review records"));
}

#[test]
fn unknown_mergeability_is_not_reported_as_ready() {
    let mut world = World::new();
    world.accept(HEAD);
    world.set("pulls/1", json!({"mergeable":null}));
    expect(&world, "unknown", json!("mergeability"));
}

#[test]
fn keys_come_from_commit_trailers_else_from_the_body() {
    let commit = |message: &str| json!({"commit":{"message":message}});
    assert_eq!(
        items(
            &[
                commit("x\n\nPlan-Item: a:ONE"),
                commit("Plan-Item: a:a:TWO")
            ],
            "Plan-Item: a:BODY"
        ),
        ["a:ONE", "a:TWO"]
    );
    assert_eq!(items(&[], "Plan-Item: a:BODY\n"), ["a:BODY"]);
    assert_eq!(
        items(
            &[],
            "Closes plangraph:WEB-DATA. See https://example.invalid/X-1 at 10:00."
        ),
        ["plangraph:WEB-DATA"]
    );
}

#[test]
fn an_unreadable_list_keeps_the_last_good_one_and_its_time() {
    let good = document(
        Ok(vec![json!({"number":1})]),
        None,
        SLUG,
        "2026-12-01T00:00:00Z",
    );
    assert_eq!(good["last_good_at"], "2026-12-01T00:00:00Z");
    assert_eq!(good["error"], Value::Null);
    let client = || -> Box<dyn Github> { Box::new(Recorded::default()) };
    let listing = collect(&client, SLUG, Path::new("/nonexistent"), |_| {
        Ok(Reviews::default())
    });
    let failed = document(listing, Some(good), SLUG, "2026-12-01T00:02:00Z");
    assert_eq!(failed["generated_at"], "2026-12-01T00:02:00Z");
    assert_eq!(failed["last_good_at"], "2026-12-01T00:00:00Z");
    assert_eq!(failed["error"], "pull request list unavailable");
    assert_eq!(failed["pull_requests"], json!([{"number":1}]));
    let never = document(Err("x".into()), None, SLUG, "2026-12-01T00:02:00Z");
    assert_eq!(never["pull_requests"], json!([]));
    assert_eq!(never["last_good_at"], Value::Null);
}

#[test]
fn an_interrupted_write_leaves_the_old_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pull-requests.json");
    fs::write(&path, "old").unwrap();
    let interrupted = replace(&path, |file| {
        file.write_all(b"ne")?;
        Err(io::Error::other("interrupted"))
    });
    assert!(interrupted.is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "old");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    replace(&path, |file| file.write_all(b"new")).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o644);
    }
}

#[test]
fn a_spent_time_limit_starts_no_command() {
    std::thread::spawn(|| {
        github::set_deadline(Instant::now());
        let error = github::command("gh", &["api", "rate_limit"]).unwrap_err();
        assert_eq!(error, "gh time limit reached");
    })
    .join()
    .unwrap();
}

#[test]
fn the_units_write_the_published_file_every_two_minutes() {
    let service = include_str!("../../../deploy/systemd/plangraph-pull-requests.service");
    for line in [
        "Type=oneshot",
        "EnvironmentFile=%h/.config/plangraph/render.env",
        "ExecStart=%h/.local/bin/plangraph pull-requests --out ${PLANGRAPH_OUT}/pull-requests.json",
    ] {
        assert!(service.lines().any(|actual| actual == line), "{line}");
    }
    let timer = include_str!("../../../deploy/systemd/plangraph-pull-requests.timer");
    assert!(timer.lines().any(|line| line == "OnUnitActiveSec=2min"));
}
