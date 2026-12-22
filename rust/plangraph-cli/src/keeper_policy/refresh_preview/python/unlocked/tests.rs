//! Drive the installed daemon over HTTP with a counting, slow `git` and watch the request lock.
mod child;
mod client;
mod fixture;
mod handler;
mod probes;
mod references;
mod startup;
mod verbs;

use super::super::super::daemon::test_support::git;
use super::super::{
    batch::{invoke, method},
    MethodDef, Raw,
};
use super::READS;
use fixture::{fetches, interpreter, post, Keeper};
use serde_json::{json, Value};
use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

fn wait_for(deadline: Duration, what: &str, done: impl Fn() -> bool) {
    let until = Instant::now() + deadline;
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_batch_of_four_fetches_the_decisions_once_and_holds_the_lock_briefly() {
    let Some((py, shims)) =
        interpreter("a_batch_of_four_fetches_the_decisions_once_and_holds_the_lock_briefly")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    keeper.calls();
    keeper.forget_holds();
    let (status, reply) = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["applied"], 4, "{reply}");
    // A fetch takes a second, so a hold that contained one would be longer.
    let held = keeper.longest_hold_ms("apply_ops");
    assert!(held < 900, "the request lock was held {held} ms");
    assert_eq!(keeper.state("demo:B"), "done");
    let calls = keeper.calls();
    assert_eq!(fetches(&calls), 1, "{calls:#?}");
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
    // The log is read at the commit that was named for it, not at a ref that may move.
    let head = git(
        &keeper.root.path().join("decisions.git"),
        &["rev-parse", "main"],
    );
    let blob = format!("cat-file blob {head}:router/docs/decisions-log.md");
    assert!(calls.iter().any(|call| call.ends_with(&blob)), "{calls:#?}");
    // Reads run in threads that never saw a write request and still start git.
    let (status, shown) = keeper.get("router", "show?key=demo:C&fmt=json");
    assert_eq!(status, 200, "{shown}");
    assert!(!keeper.calls().is_empty(), "{shown}");
}

#[test]
fn refused_and_replayed_requests_fetch_nothing() {
    let Some((py, shims)) = interpreter("refused_and_replayed_requests_fetch_nothing") else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    keeper.calls();
    let (status, reply) = keeper.post("reviewer", "apply_ops", &keeper.close_batch());
    assert_eq!(status, 403, "{reply}");
    let invalid = json!({"ops": [{"op": "close_on_decision"}]});
    let (status, reply) = keeper.post("router", "apply_ops", &invalid);
    assert_eq!(status, 400, "{reply}");
    assert_eq!(keeper.calls(), Vec::<String>::new());

    let claim = json!({"key": "demo:A"});
    let keyed = || {
        let token = &keeper.tokens["l1"];
        py.native(|| post(&keeper.url, token, "claim", &claim, Some("claim-once")))
    };
    let first = keyed();
    assert_eq!(first.0, 200, "{first:?}");
    assert!(fetches(&keeper.calls()) > 0);
    assert_eq!(keyed(), first);
    assert_eq!(keeper.calls(), Vec::<String>::new());
}

#[test]
fn an_item_changed_while_the_reads_ran_is_refused() {
    let Some((py, shims)) = interpreter("an_item_changed_while_the_reads_ran_is_refused") else {
        return;
    };
    let keeper = Keeper::start(&py, shims.clone());
    keeper.ready();
    let batch = keeper.close_batch();
    fs::write(shims.join("gate"), "log").unwrap();
    let token = keeper.tokens["router"].clone();
    let url = keeper.url.clone();
    let (refused, moved) = py.native(|| {
        let first = {
            let (url, token) = (url.clone(), token.clone());
            std::thread::spawn(move || post(&url, &token, "apply_ops", &batch, None))
        };
        wait_for(Duration::from_secs(20), "git log", || {
            shims.join("waiting").exists()
        });
        // The lock is free while git runs, so another writer moves the item now.
        let started = Instant::now();
        let body = json!({"key": "demo:B", "state": "claimed"});
        let moved = post(&url, &token, "set_legacy_state", &body, None);
        assert!(started.elapsed() < Duration::from_secs(5));
        fs::remove_file(shims.join("gate")).unwrap();
        (first.join().unwrap(), moved)
    });
    assert_eq!(moved.0, 200, "{moved:?}");
    assert_eq!(refused.0, 409, "{refused:?}");
    assert_eq!(
        refused.1,
        json!({"error": "conflict", "msg": "demo:B changed under the transaction"})
    );
    assert_eq!(keeper.state("demo:B"), "claimed");
}

#[test]
fn a_failed_fetch_refuses_with_the_code_and_text_of_today() {
    let Some((py, shims)) = interpreter("a_failed_fetch_refuses_with_the_code_and_text_of_today")
    else {
        return;
    };
    let keeper = Keeper::unrecorded(&py, shims);
    git(
        &keeper.root.path().join("decisions"),
        &["remote", "set-url", "origin", "/nonexistent/decisions.git"],
    );
    let today = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_ne!(today.0, 200, "{today:?}");
    keeper.under_lock();
    crate::keeper_policy::refresh_preview::daemon::before_listening(&py).unwrap();
    keeper.ready();
    keeper.calls();
    let now = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_eq!(now, today);
    let calls = keeper.calls();
    assert_eq!(fetches(&calls), 1, "{calls:#?}");
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
}

#[test]
fn a_decisions_read_past_its_configured_time_refuses_as_today() {
    let Some((py, shims)) =
        interpreter("a_decisions_read_past_its_configured_time_refuses_as_today")
    else {
        return;
    };
    let keeper = Keeper::configured(&py, shims.clone(), &json!({"go_row_read_timeout_s": 4}));
    // From here a fetch takes longer than one decisions read may.
    fs::write(shims.join("delay-fetch"), "6").unwrap();
    let today = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_ne!(today.0, 200, "{today:?}");
    crate::keeper_policy::refresh_preview::daemon::before_listening(&py).unwrap();
    keeper.under_lock();
    assert_eq!(
        keeper.post("router", "apply_ops", &keeper.close_batch()),
        today
    );
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
    assert_eq!(keeper.state("demo:B"), "open");
}

#[test]
fn the_decisions_document_names_the_ref_and_commit_it_was_read_at() {
    let Some((py, shims)) =
        interpreter("the_decisions_document_names_the_ref_and_commit_it_was_read_at")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    let log = keeper
        .root
        .path()
        .join("decisions/router/docs/decisions-log.md");
    let yes = py.module("builtins").unwrap().attr("True").unwrap();
    let adapter = py
        .module("plangraph.keeper.evidence_decisions")
        .unwrap()
        .attr("DecisionsAdapter")
        .unwrap()
        .call(
            &[&py.text(log.to_str().unwrap()).unwrap()],
            &[("from_origin", &yes)],
        )
        .unwrap();
    let document = adapter.method("_read_document", &[]).unwrap();
    let head = git(
        &keeper.root.path().join("decisions.git"),
        &["rev-parse", "main"],
    );
    let named = |name| py.decode(&document.attr(name).unwrap()).unwrap();
    assert_eq!(named("commit"), head);
    assert_eq!(named("ref"), "origin/main");
    assert_eq!(py.decode(&document).unwrap(), fixture::DECISIONS);
}

#[test]
fn the_blob_of_a_decisions_read_gets_only_the_time_that_naming_its_commit_left() {
    let Some((py, shims)) =
        interpreter("the_blob_of_a_decisions_read_gets_only_the_time_that_naming_its_commit_left")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims.clone());
    let log = keeper
        .root
        .path()
        .join("decisions/router/docs/decisions-log.md");
    let yes = py.module("builtins").unwrap().attr("True").unwrap();
    let adapter = py
        .module("plangraph.keeper.evidence_decisions")
        .unwrap()
        .attr("DecisionsAdapter")
        .unwrap()
        .call(
            &[&py.text(log.to_str().unwrap()).unwrap()],
            &[
                ("from_origin", &yes),
                ("read_timeout_s", &py.int(12).unwrap()),
            ],
        )
        .unwrap();
    // Each of the two rev-parse calls takes 4 of the 12 seconds; the blob read hangs.
    for (step, seconds) in [("fetch", "0"), ("rev-parse", "4"), ("cat-file", "30")] {
        fs::write(shims.join(format!("delay-{step}")), seconds).unwrap();
    }
    let started = Instant::now();
    let read = adapter.attr("_read_document").unwrap();
    let document = read.call_preserving_error(&[], || Ok(())).unwrap();
    let took = started.elapsed();
    assert!(document.is_none());
    py.clear_exception();
    let calls = keeper.calls();
    assert!(
        calls.iter().any(|call| call.starts_with("cat-file\t")),
        "{calls:#?}"
    );
    // With the time of before the second rev-parse the blob would end after 16 seconds.
    assert!(took < Duration::from_secs(14), "the read took {took:?}");
}

/// Merge `count` commits of one writer for `key` into the code checkout's `main`.
fn merge_of(keeper: &Keeper<'_>, number: usize, count: usize, key: &str) -> String {
    let code = keeper.root.path().join("code");
    let branch = format!("pull-{number}");
    git(&code, &["checkout", "-q", "-b", &branch]);
    let message = format!("work\n\nPlan-Item: {key}\nWriter: claude-sonnet-5-6 s1 (t1)");
    for _ in 0..count {
        git(&code, &["commit", "--allow-empty", "-qm", &message]);
    }
    git(&code, &["checkout", "-q", "main"]);
    let subject = format!("Merge pull request #{number} from fixture/{branch}");
    git(&code, &["merge", "--no-ff", "-qm", &subject, &branch]);
    git(&code, &["push", "-q", "origin", "main"]);
    git(&code, &["rev-parse", "HEAD"])
}

#[test]
fn a_verdict_over_a_merge_of_many_commits_succeeds_in_one_request() {
    let Some((py, shims)) =
        interpreter("a_verdict_over_a_merge_of_many_commits_succeeds_in_one_request")
    else {
        return;
    };
    // Room for a loaded test host: the time budget has a test of its own.
    let keeper = Keeper::configured_recorded(&py, shims, &json!({"claim_preflight_s": 120}));
    keeper.ready();
    for (number, count, key) in [(9, 65, "demo:C"), (10, 200, "demo:D")] {
        let body = json!({"key": key, "kind": "commit",
                          "ref": {"sha": merge_of(&keeper, number, count, key)}});
        let (status, reply) = keeper.post("router", "add_evidence_router", &body);
        assert_eq!(reply["verified"], true, "{status} {reply}");
        let (status, reply) = keeper.post("l1", "submit", &json!({"key": key, "epoch": 1}));
        assert_eq!(status, 200, "{reply}");
        keeper.under_lock();
        if count == 65 {
            // Seat evidence reads the writers of every landed commit: one read, not three each.
            READS.store(20, Ordering::SeqCst);
            let seat = json!({"key": key, "kind": "claude-seat", "ref": {}});
            let (status, reply) = keeper.post("router", "add_evidence_router", &seat);
            assert_eq!(status, 200, "{reply}");
            READS.store(1024, Ordering::SeqCst);
        }
        let started = Instant::now();
        let body = json!({"key": key, "ok": true});
        let (status, reply) = keeper.post("reviewer", "verdict", &body);
        eprintln!("verdict over {count} commits: {:?}", started.elapsed());
        assert_eq!(status, 200, "{reply}");
        assert_eq!(keeper.state(key), "done", "{reply}");
        assert_eq!(keeper.under_lock(), Vec::<String>::new());
    }
}

#[test]
fn a_fetch_that_rewrites_the_branch_drops_the_answers_read_before_it() {
    let Some((py, shims)) =
        interpreter("a_fetch_that_rewrites_the_branch_drops_the_answers_read_before_it")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    let code = keeper.root.path().join("code");
    let message = "work\n\nPlan-Item: demo:C";
    git(&code, &["commit", "--allow-empty", "-qm", message]);
    git(&code, &["push", "-q", "origin", "main"]);
    let dropped = git(&code, &["rev-parse", "HEAD"]);
    // Origin's main is rewritten to leave that commit out; only a fetch can show it.
    let root = keeper.root.path();
    git(root, &["clone", "-q", "code.git", "elsewhere"]);
    let elsewhere = root.join("elsewhere");
    git(&elsewhere, &["reset", "-q", "--hard", &keeper.sha]);
    let message = "late\n\nPlan-Item: demo:C";
    git(&elsewhere, &["commit", "--allow-empty", "-qm", message]);
    git(&elsewhere, &["push", "-qf", "origin", "main"]);
    let late = git(&elsewhere, &["rev-parse", "HEAD"]);
    let ops = [commit_op(&dropped), commit_op(&late)];
    let body = json!({"batch_ref": keeper.batch_ref(), "ops": ops});
    keeper.calls();
    keeper.under_lock();
    let (status, reply) = keeper.post("router", "apply_ops", &body);
    assert_eq!(status, 200, "{reply}");
    let results = &reply["results"];
    assert_eq!(results[0]["verified"], false, "{reply}");
    let detail = results[0]["detail"].as_str().unwrap();
    assert!(detail.contains("not an ancestor"), "{reply}");
    assert_eq!(results[1]["verified"], true, "{reply}");
    let calls = keeper.calls();
    assert_eq!(fetches(&calls), 1, "{calls:#?}");
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
}

/// Push a commit for `demo:C` to the code origin that the keeper's checkout does not have.
fn commit_on_origin(keeper: &Keeper<'_>) -> String {
    let root = keeper.root.path();
    git(root, &["clone", "-q", "code.git", "elsewhere"]);
    let elsewhere = root.join("elsewhere");
    let message = "late\n\nPlan-Item: demo:C";
    git(&elsewhere, &["commit", "--allow-empty", "-qm", message]);
    git(&elsewhere, &["push", "-q", "origin", "main"]);
    git(&elsewhere, &["rev-parse", "HEAD"])
}

fn commit_evidence(sha: &str) -> Value {
    json!({"key": "demo:C", "kind": "commit", "ref": {"sha": sha}})
}

#[test]
fn a_commit_that_exists_only_after_the_fetch_is_verified_in_the_same_request() {
    let Some((py, shims)) =
        interpreter("a_commit_that_exists_only_after_the_fetch_is_verified_in_the_same_request")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    let sha = commit_on_origin(&keeper);
    keeper.calls();
    let (status, reply) = keeper.post("router", "add_evidence_router", &commit_evidence(&sha));
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["verified"], true, "{reply}");
    let calls = keeper.calls();
    assert_eq!(fetches(&calls), 1, "{calls:#?}");
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
}

/// Make one checkout hold both the decisions log and the work of project `demo`, and let the
/// git readers fetch it each time they miss.
fn share_repository(keeper: &Keeper<'_>) -> std::path::PathBuf {
    let py = keeper.py;
    let decisions = keeper.root.path().join("decisions");
    let git_adapter = keeper
        .store
        .method("_adapter", &[&py.text("git").unwrap()])
        .unwrap();
    let entry = py
        .json(&json!({"path": decisions, "ref": "origin/main"}))
        .unwrap();
    // The adapter takes the ref of the first project that names the checkout.
    for project in ["demo", "decisions"] {
        git_adapter
            .attr("_repos")
            .unwrap()
            .method("__setitem__", &[&py.text(project).unwrap(), &entry])
            .unwrap();
    }
    // No cooldown, so that only the record keeps a repeat from fetching again.
    git_adapter
        .set("_fetch_interval", &py.int(0).unwrap())
        .unwrap();
    decisions
}

/// Commit an empty change for `demo:C` and push it, or only commit it.
fn work_commit(checkout: &std::path::Path, subject: &str) -> String {
    let message = format!("{subject}\n\nPlan-Item: demo:C");
    git(checkout, &["commit", "--allow-empty", "-qm", &message]);
    git(checkout, &["rev-parse", "HEAD"])
}

fn commit_op(sha: &str) -> Value {
    json!({"op": "add_evidence", "key": "demo:C", "kind": "commit", "ref": {"sha": sha}})
}

fn decision_op() -> Value {
    json!({"op": "add_evidence", "key": "demo:F", "kind": "decision", "ref": {"id": "D-1000"}})
}

#[test]
fn a_later_fetch_drops_the_answer_of_a_reader_that_fetched_itself() {
    let Some((py, shims)) =
        interpreter("a_later_fetch_drops_the_answer_of_a_reader_that_fetched_itself")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims.clone());
    keeper.ready();
    let checkout = share_repository(&keeper);
    let base = git(&checkout, &["rev-parse", "HEAD"]);
    let commit = work_commit(&checkout, "work");
    git(&checkout, &["push", "-q", "origin", "main"]);
    // The checkout's tracking branch is behind, so the ancestry check has to fetch.
    git(
        &checkout,
        &["update-ref", "refs/remotes/origin/main", &base],
    );
    let root = keeper.root.path();
    git(root, &["clone", "-q", "decisions.git", "elsewhere"]);
    let elsewhere = root.join("elsewhere");
    git(&elsewhere, &["reset", "-q", "--hard", &base]);
    work_commit(&elsewhere, "rewritten");
    // Hold the decisions read before its fetch, after that check, and rewrite origin's main.
    fs::write(shims.join("gate"), "rev-parse").unwrap();
    let body = json!({"batch_ref": keeper.batch_ref(), "ops": [commit_op(&commit), decision_op()]});
    let token = keeper.tokens["router"].clone();
    let url = keeper.url.clone();
    let (status, reply) = py.native(|| {
        let batch = std::thread::spawn(move || post(&url, &token, "apply_ops", &body, None));
        wait_for(Duration::from_secs(20), "the decisions read", || {
            shims.join("waiting").exists()
        });
        git(&elsewhere, &["push", "-qf", "origin", "main"]);
        fs::remove_file(shims.join("gate")).unwrap();
        batch.join().unwrap()
    });
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["results"][0]["verified"], false, "{reply}");
    let detail = reply["results"][0]["detail"].as_str().unwrap();
    assert!(detail.contains("not an ancestor"), "{reply}");
    assert_eq!(reply["results"][1]["verified"], true, "{reply}");
}

#[test]
fn a_decisions_read_that_is_repeated_reads_the_commit_it_first_named() {
    let Some((py, shims)) =
        interpreter("a_decisions_read_that_is_repeated_reads_the_commit_it_first_named")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims.clone());
    keeper.ready();
    let checkout = share_repository(&keeper);
    let first = git(&checkout, &["rev-parse", "HEAD"]);
    // Origin's next main withdraws the decision and holds a commit the checkout does not have.
    let root = keeper.root.path();
    git(root, &["clone", "-q", "decisions.git", "elsewhere"]);
    let elsewhere = root.join("elsewhere");
    let log = elsewhere.join("router/docs/decisions-log.md");
    let kept: String = fixture::DECISIONS
        .lines()
        .filter(|row| !row.contains("D-1000"))
        .map(|row| format!("{row}\n"))
        .collect();
    fs::write(log, kept).unwrap();
    git(&elsewhere, &["commit", "-qam", "withdraw"]);
    let late = work_commit(&elsewhere, "late");
    fs::write(shims.join("gate"), "cat-file").unwrap();
    let body = json!({"batch_ref": keeper.batch_ref(), "ops": [decision_op(), commit_op(&late)]});
    let token = keeper.tokens["router"].clone();
    let url = keeper.url.clone();
    keeper.calls();
    let (status, reply) = py.native(|| {
        let batch = std::thread::spawn(move || post(&url, &token, "apply_ops", &body, None));
        wait_for(Duration::from_secs(20), "the decisions blob", || {
            shims.join("waiting").exists()
        });
        git(&elsewhere, &["push", "-q", "origin", "main"]);
        fs::remove_file(shims.join("gate")).unwrap();
        batch.join().unwrap()
    });
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["results"][0]["verified"], true, "{reply}");
    assert_eq!(reply["results"][1]["verified"], true, "{reply}");
    let calls = keeper.calls();
    let blobs: Vec<_> = calls
        .iter()
        .filter(|call| call.contains("cat-file blob"))
        .collect();
    assert!(blobs.len() > 1, "the read was not repeated: {calls:#?}");
    let named = format!("cat-file blob {first}:");
    assert!(blobs.iter().all(|call| call.contains(&named)), "{blobs:#?}");
}

#[test]
fn seat_evidence_with_an_unknown_merge_repository_is_refused_as_before() {
    let Some((py, shims)) =
        interpreter("seat_evidence_with_an_unknown_merge_repository_is_refused_as_before")
    else {
        return;
    };
    let keeper = Keeper::unrecorded(&py, shims);
    let mut item = fixture::item("W");
    item["under"] = json!("demo:GOAL");
    item["note"] = json!("Merge-Repo: nowhere");
    keeper.run("create_items", "router", &[&py.json(&[item]).unwrap()]);
    keeper.claim("l1", "demo:W");
    let body = json!({"key": "demo:W", "kind": "claude-seat", "ref": {}});
    let today = keeper.post("router", "add_evidence_router", &body);
    assert_eq!(today.1["error"], "evidence_unverified", "{today:?}");
    assert_eq!(today.1["msg"], "merge_repo_unknown: nowhere", "{today:?}");
    crate::keeper_policy::refresh_preview::daemon::before_listening(&py).unwrap();
    keeper.under_lock();
    assert_eq!(keeper.post("router", "add_evidence_router", &body), today);
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
}

static ACQUIRE: MethodDef = method(c"test_reader_gate", acquire);
static ARRIVED: AtomicUsize = AtomicUsize::new(0);

/// Count a reader that arrives at its repository's turn, then wait for the turn.
unsafe extern "C" fn acquire(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |_, lock, _| {
        ARRIVED.fetch_add(1, Ordering::SeqCst);
        lock.method("acquire", &[]).map(Some)
    })
}

/// Put a counting lock where the git readers of `repository` take their turns.
fn watch_turns(keeper: &Keeper<'_>, repository: &str) {
    let py = keeper.py;
    let adapter = py
        .module("plangraph.keeper.evidence_git")
        .unwrap()
        .attr("GitAdapter")
        .unwrap();
    let payload = adapter
        .attr("__dict__")
        .unwrap()
        .method("__getitem__", &[&py.text("commit_exists").unwrap()])
        .unwrap()
        .attr("func")
        .unwrap()
        .attr("__self__")
        .unwrap();
    let turns = payload.tuple_at(0).unwrap().tuple_at(3).unwrap();
    let threading = py.module("threading").unwrap();
    let lock = threading.method("Lock", &[]).unwrap();
    let counting = py.scoped_callable(&ACQUIRE, &lock).unwrap();
    let gate = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(
            &[],
            &[
                ("acquire", &counting),
                ("release", &lock.attr("release").unwrap()),
            ],
        )
        .unwrap();
    turns
        .method("__setitem__", &[&py.text(repository).unwrap(), &gate])
        .unwrap();
}

#[test]
fn a_fetch_another_request_has_on_its_way_does_not_leave_a_commit_unverified() {
    let Some((py, shims)) =
        interpreter("a_fetch_another_request_has_on_its_way_does_not_leave_a_commit_unverified")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims.clone());
    keeper.ready();
    watch_turns(&keeper, keeper.root.path().join("code").to_str().unwrap());
    let body = commit_evidence(&commit_on_origin(&keeper));
    fs::write(shims.join("gate"), "fetch").unwrap();
    let token = keeper.tokens["router"].clone();
    let url = keeper.url.clone();
    let (held, other) = py.native(|| {
        let add = || {
            let (url, token, body) = (url.clone(), token.clone(), body.clone());
            std::thread::spawn(move || post(&url, &token, "add_evidence_router", &body, None))
        };
        let held = add();
        wait_for(Duration::from_secs(20), "the first fetch", || {
            shims.join("waiting").exists()
        });
        // The first request has stamped the adapter's cooldown and its fetch is held.
        let other = add();
        wait_for(
            Duration::from_secs(20),
            "the second request at the reader",
            || ARRIVED.load(Ordering::SeqCst) >= 2,
        );
        fs::remove_file(shims.join("gate")).unwrap();
        (held.join().unwrap(), other.join().unwrap())
    });
    assert_eq!(other.1["verified"], true, "{other:?}");
    assert_eq!(held.1["verified"], true, "{held:?}");
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
}
