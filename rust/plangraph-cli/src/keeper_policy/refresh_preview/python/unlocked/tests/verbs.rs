//! One or more requests for every writing verb, each asserting what it started and where.
mod setup;
mod table;

use super::fixture::{interpreter, Keeper};
use serde_json::json;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
use table::requests;
use Expect::{Done, Locked, Rechecks, Refused, Starts};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Expect {
    /// Succeeds, with nothing started under the lock.
    Done,
    /// Succeeds, starting a process or connection, none under the lock.
    Starts,
    /// Changes something outside the keeper, so it starts under the lock.
    Locked,
    /// Succeeds; under the lock it only re-reads the default tip inside each item's transaction.
    Rechecks,
    /// Refused with this status and code, starting nothing.
    Refused(u16, &'static str),
}

/// Verbs whose work needs a run token, a run record or a host token: only their refusal runs.
const UNREACHED: [&str; 6] = [
    "admit_seat_verdict",
    "bind_seat_verdict",
    "ingest_host_sample",
    "mint_run_token",
    "replay",
    "write_receipt",
];

/// Let the background scan a refresh control started publish before the next request.
fn wait_for_scan(keeper: &Keeper<'_>) {
    let py = keeper.py;
    let refresh = keeper.server.attr("merge_refresh").unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while py.decode(&refresh.attr("state").unwrap()).unwrap() == "running" {
        assert!(Instant::now() < deadline, "the merge scan did not finish");
        py.native(|| std::thread::sleep(Duration::from_millis(50)));
    }
}

#[test]
fn every_writing_verb_starts_nothing_under_the_lock_that_could_leave_it() {
    let Some((py, shims)) =
        interpreter("verbs::every_writing_verb_starts_nothing_under_the_lock_that_could_leave_it")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    let fixtures = setup::prepare(&keeper);
    keeper.ready();
    let rows = requests(&keeper, &fixtures.branch);
    let verb_of = |path: &'static str| path.split('/').next().unwrap();
    let reached: BTreeSet<_> = rows
        .iter()
        .filter(|row| !matches!(row.3, Refused(..)))
        .map(|row| verb_of(row.0))
        .collect();
    let refused: BTreeSet<_> = rows
        .iter()
        .map(|row| verb_of(row.0))
        .filter(|verb| !reached.contains(verb))
        .collect();
    assert_eq!(refused.into_iter().collect::<Vec<_>>(), UNREACHED);
    let served = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .attr("WRITE_VERBS")
        .unwrap();
    let served = py
        .module("builtins")
        .unwrap()
        .method("sorted", &[&served])
        .unwrap();
    let served: Vec<String> = served.decode_json().unwrap();
    let listed: BTreeSet<_> = rows.iter().map(|row| verb_of(row.0)).collect();
    assert_eq!(listed.into_iter().collect::<Vec<_>>(), served);

    let mut wrong = Vec::new();
    for (path, principal, body, expect) in rows {
        keeper.calls();
        keeper.under_lock();
        keeper.started();
        fixtures.requests.method("clear", &[]).unwrap();
        let (status, reply) = keeper.post(principal, path, &body);
        if body["refresh"] == "start" {
            wait_for_scan(&keeper);
        }
        let (calls, held, started) = (keeper.calls(), keeper.under_lock(), keeper.started());
        let success = status == 200 || status == 204;
        let fine = match expect {
            Done => success && held.is_empty(),
            Starts => success && held.is_empty() && !started.is_empty(),
            Locked => success && !held.is_empty(),
            // The re-read of the tip is inside the transaction that relies on it.
            Rechecks => {
                success
                    && !held.is_empty()
                    && held
                        .iter()
                        .all(|seen| seen.contains("\ttrue\t") && seen.contains("'rev-parse'"))
            }
            Refused(code, error) => {
                status == code && reply["error"] == error && held.is_empty() && started.is_empty()
            }
        };
        let github: Vec<String> = fixtures.requests.decode_json().unwrap();
        let event = match verb_of(path) {
            // One pull request opened and one push, both inside one hold of the lock.
            "phase_finish" => {
                let holds = |needle: &str| -> Vec<&str> {
                    held.iter()
                        .filter(|seen| seen.contains(needle))
                        .filter_map(|seen| seen.split('\t').next())
                        .collect()
                };
                let (push, open) = (holds("'push'"), holds("'POST'"));
                // Every GitHub request, the lookups too, is made in that hold.
                let asked = holds("'socket.connect'");
                reply["state"] == "waiting_ci"
                    && github.iter().filter(|method| *method == "POST").count() == 1
                    && calls
                        .iter()
                        .filter(|call| call.starts_with("push\t"))
                        .count()
                        == 1
                    && push.len() == 1
                    && push == open
                    && asked.len() == github.len()
                    && asked.iter().all(|hold| *hold == push[0])
            }
            // One signal, sent under the lock and nowhere else.
            "answer_question" | "resignal_question" => {
                let signals = |seen: &[String]| {
                    seen.iter()
                        .filter(|seen| seen.contains("('127.0.0.1', 9)"))
                        .count()
                };
                signals(&started) == 1 && signals(&held) == 1
            }
            "add_evidence_router" if body["kind"] == "semaphore-task" => {
                started.iter().any(|seen| seen.contains("socket.connect"))
                    && reply.to_string().contains("semaphore fetch failed")
            }
            // The scan published a usable index and the close noted the landed part.
            "close_merged_auto" if body["apply"] == true => {
                let note = keeper.item_field("demo:G", "note");
                reply["scan_errors"] == json!({})
                    && reply["parts"] != json!([])
                    && note.to_string().contains("Merged part: demo PR #8")
            }
            "land" => {
                reply["token"] == 1 && keeper.lock_owner("owner/fixture").starts_with("router:")
            }
            _ => true,
        };
        if !(fine && event) {
            wrong.push(format!(
                "{path} {body}: expected {expect:?}, got {status} {} started={} held={held:?}",
                reply.to_string().chars().take(300).collect::<String>(),
                started.len(),
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
