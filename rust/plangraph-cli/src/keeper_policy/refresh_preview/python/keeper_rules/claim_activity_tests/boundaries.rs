use super::{
    clock, keeper_handler, watchdog, watchdog_fixture, watchdog_request, Fixture, KEY, START,
};
use crate::feeder::{Env, Transport};
use crate::keeper_policy::claim_watchdog;
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, interpreter_with,
};
use crate::keeper_policy::refresh_preview::python::{
    batch::{invoke, method},
    claim_activity::evaluate,
    MethodDef, Python, Raw,
};
use pg_worker_core::executable_test_support::write_executable;
use serde_json::{json, Value};
use std::{cell::Cell, fs, time::Instant};

/// Set up an idle, renewed claim that would otherwise be released on this pass.
pub(super) fn release_candidate(py: &Python, fixture: &Fixture<'_>) -> Value {
    let clock = clock(py, fixture);
    let claim = fixture
        .call("claim", "lead", &[json!(KEY), json!(86_400)])
        .unwrap();
    fixture
        .call("set_priority", "router", &[json!(KEY), json!(10)])
        .unwrap();
    clock
        .set("return_value", &py.json(&(START + 7 * 3600)).unwrap())
        .unwrap();
    fixture
        .call("heartbeat", "lead", &[json!(KEY), claim["epoch"].clone()])
        .unwrap();
    claim["epoch"].clone()
}

static LATE_HOLD: MethodDef = method(c"fixture_late_claim_hold", late_hold);
static READ_LATE_HOLD: MethodDef = method(c"fixture_read_late_hold", read_late_hold);

/// Read the late hold only if Keeper has tightened the locked I/O budget.
unsafe extern "C" fn read_late_hold(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, rows, _| {
        let timing = py.module("plangraph.keeper.timing")?;
        let limit: f64 = timing.method("io_timeout", &[&py.int(8)?])?.decode_json()?;
        if limit > 0.25 {
            return Err("late hold exceeded its I/O budget".into());
        }
        Ok(Some(rows))
    })
}

/// Publish the hold after observation, when the principal is rechecked in the transaction.
unsafe extern "C" fn late_hold(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |_, payload, args| {
        let result = payload
            .tuple_at(0)?
            .forward_preserving_error(&args, || Ok(()))?;
        if result.is_some() && payload.tuple_at(1)?.attr("in_transaction")?.truth()? {
            payload
                .tuple_at(2)?
                .set("side_effect", &payload.tuple_at(3)?)?;
        }
        Ok(result)
    })
}

/// A protected hold appearing after observation keeps the live claim.
#[test]
fn claim_activity_watchdog_rechecks_a_late_hold_inside_the_transaction() {
    let Some(py) = interpreter_for(
        module_path!(),
        "claim_activity_watchdog_rechecks_a_late_hold_inside_the_transaction",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    let decisions = watchdog_fixture(&py, &fixture, true);
    let epoch = release_candidate(&py, &fixture);
    let hold = format!(
        "| D-1 | demo | HOLD idle-claim {KEY} {epoch} 2027-03-01T00:00:00Z | routing | review |"
    );
    let rows = py.json(&json!({"D-1":[hold]})).unwrap();
    let read = py.scoped_callable(&READ_LATE_HOLD, &rows).unwrap();
    let original = fixture.store.attr("_check_principal").unwrap();
    let payload = py
        .arguments(&[&original, &fixture.conn, &decisions, &read])
        .unwrap();
    let callback = py.scoped_callable(&LATE_HOLD, &payload).unwrap();
    fixture.store.set("_check_principal", &callback).unwrap();
    let digest = watchdog(&py, &fixture, "router", false).unwrap();
    assert_eq!(digest["idle_claims"][0]["action"], "held");
    assert_eq!(fixture.show(KEY)["state"], "claimed");
}

/// Follow the real route cursor across size limits and the same evaluator across an expired budget.
#[test]
fn claim_activity_watchdog_visits_each_claim_across_size_and_budget_pages() {
    let Some(py) = interpreter_for(
        module_path!(),
        "claim_activity_watchdog_visits_each_claim_across_size_and_budget_pages",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    watchdog_fixture(&py, &fixture, true);
    clock(&py, &fixture);
    let expected: Vec<_> = (0..252).map(|n| format!("demo:PAGE-{n:03}")).collect();
    // Missing activity histories report each visited key without starting Git.
    for key in &expected {
        fixture.sql(&format!("INSERT INTO items(key, project, id, state, claimed_by, lease_until) VALUES ('{key}', 'demo', '{}', 'claimed', 'lead', '2027-03-01T00:00:00Z')", &key[5..]));
    }
    let principal = fixture.principal("router");
    for exhausted in [true, false] {
        let mut visited = Vec::new();
        let mut after = String::new();
        let mut lengths = Vec::new();
        loop {
            let page = if exhausted && after.is_empty() {
                evaluate(
                    &py,
                    &fixture.store,
                    &principal,
                    &after,
                    false,
                    false,
                    Instant::now(),
                )
                .unwrap()
            } else {
                watchdog_request(
                    &py,
                    &fixture,
                    "router",
                    &json!({"shadow":true,"after":after}),
                )
                .unwrap()
            };
            let rows = page["idle_claims"].as_array().unwrap();
            lengths.push(rows.len());
            visited.extend(
                rows.iter()
                    .map(|row| row["key"].as_str().unwrap().to_owned()),
            );
            let Some(next_after) = page["next_after"].as_str() else {
                break;
            };
            assert!(next_after > after.as_str(), "{page}");
            assert_eq!(Some(next_after), visited.last().map(String::as_str));
            after = next_after.to_owned();
        }
        assert_eq!(
            lengths,
            if exhausted {
                vec![1, 250, 1]
            } else {
                vec![250, 2]
            }
        );
        assert_eq!(visited, expected);
    }
}

static READ: MethodDef = method(c"fixture_competing_keeper_read", competing_read);
static OBSERVE: MethodDef = method(c"fixture_wait_for_keeper_read", observe);

/// Use the same request lock and a real Keeper read on a separate request thread.
unsafe extern "C" fn competing_read(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, _| {
        py.with(&payload.tuple_at(0)?, |_| {
            let reply = payload.tuple_at(1)?.method(
                "_read",
                &[
                    &py.text("show")?,
                    &py.text(KEY)?,
                    &py.json(&json!({"fmt":["json"]}))?,
                    &payload.tuple_at(2)?,
                ],
            )?;
            payload.tuple_at(3)?.set("reply", &reply.tuple_at(0)?)?;
            py.dict().map(Some)
        })
    })
}

/// Allow the competing request to finish while the watchdog is still observing.
unsafe extern "C" fn observe(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, _| {
        let thread = payload.tuple_at(0)?;
        thread.method("start", &[])?;
        thread.method("join", &[&py.int(2)?])?;
        payload
            .tuple_at(1)?
            .set("blocked", &thread.method("is_alive", &[])?)?;
        py.dict().map(Some)
    })
}

/// A timed watchdog request yields the real request lock while observing external state.
#[test]
fn claim_activity_watchdog_lets_another_keeper_request_finish_during_observation() {
    let Some(py) = interpreter_for(
        module_path!(),
        "claim_activity_watchdog_lets_another_keeper_request_finish_during_observation",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    let decisions = watchdog_fixture(&py, &fixture, true);
    release_candidate(&py, &fixture);
    let timing = py.module("plangraph.keeper.timing").unwrap();
    let lock = timing.method("KeeperLock", &[]).unwrap();
    let timer = |verb| {
        timing
            .attr("RequestTimer")
            .unwrap()
            .call(&[&lock], &[("verb", &py.text(verb).unwrap())])
            .unwrap()
    };
    let handler = keeper_handler(&py, &fixture);
    let outcome = py
        .module("types")
        .unwrap()
        .method("SimpleNamespace", &[])
        .unwrap();
    let read = py
        .scoped_callable(
            &READ,
            &py.arguments(&[
                &timer("show"),
                &handler,
                &fixture.principal("router"),
                &outcome,
            ])
            .unwrap(),
        )
        .unwrap();
    let thread = py
        .module("threading")
        .unwrap()
        .attr("Thread")
        .unwrap()
        .call(&[], &[("target", &read)])
        .unwrap();
    let observe = py
        .scoped_callable(&OBSERVE, &py.arguments(&[&thread, &outcome]).unwrap())
        .unwrap();
    decisions.set("side_effect", &observe).unwrap();
    let digest = py
        .with(&timer("claim_watchdog"), |_| {
            watchdog(&py, &fixture, "router", true)
        })
        .unwrap();
    thread.method("join", &[&py.int(2).unwrap()]).unwrap();
    assert!(!thread.method("is_alive", &[]).unwrap().truth().unwrap());
    assert_eq!(digest["idle_claims"][0]["action"], "would_release");
    assert_eq!(
        outcome
            .attr("reply")
            .unwrap()
            .decode_json::<Value>()
            .unwrap()["key"],
        KEY
    );
    assert!(
        !outcome.attr("blocked").unwrap().truth().unwrap(),
        "Keeper read was blocked during observation"
    );
}

struct Keeper<'py> {
    py: &'py Python,
    fixture: &'py Fixture<'py>,
    drop_release_reply: Cell<bool>,
}

impl Transport for Keeper<'_> {
    /// Connect the production scanner to the real Keeper dispatch without a socket.
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        assert_eq!(verb, "claim_watchdog");
        let reply = watchdog_request(self.py, self.fixture, "router", &body.unwrap())?;
        if self.drop_release_reply.get()
            && reply["idle_claims"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["action"] == "released"))
        {
            self.drop_release_reply.set(false);
            return Err("fixture lost the committed release reply".into());
        }
        Ok(reply)
    }
}

/// A refused release notice is retried with the same ID after the claim is open.
#[test]
fn claim_activity_watchdog_retries_a_failed_release_notice_on_the_next_run() {
    let Some(py) = interpreter_with(
        module_path!(),
        "claim_activity_watchdog_retries_a_failed_release_notice_on_the_next_run",
        |child| {
            let root = tempfile::tempdir().unwrap();
            let site = root.path().join("site.toml");
            fs::write(
                &site,
                format!("[paths]\nfleet_msg = {:?}\n", root.path().join("fleet-msg")),
            )
            .unwrap();
            child.env("PLANGRAPH_SITE_CONFIG", site);
            write_executable(
                root.path().join("fleet-msg"),
                r#"#!/bin/sh
dir=${0%/*}
printf '%s\n' "$*" >> "$dir/attempts"
if [ "$5" = routing ] && [ ! -e "$dir/refused" ]; then
    : > "$dir/refused"
    exit 1
fi
printf '%s\n' "$*" >> "$dir/sent"
printf '%s\n' 'sent aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa seq=1'
"#,
            );
            root
        },
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    watchdog_fixture(&py, &fixture, true);
    release_candidate(&py, &fixture);
    let config = fixture.root.path().join("keeper.json");
    let keeper = Keeper {
        py: &py,
        fixture: &fixture,
        drop_release_reply: Cell::new(false),
    };
    let site = std::path::PathBuf::from(std::env::var_os("PLANGRAPH_SITE_CONFIG").unwrap());
    let root = site.parent().unwrap();
    let run = || claim_watchdog::scan(&keeper, &config, &Env::new(), false);
    assert!(
        run().is_err(),
        "fixture should refuse the first routing notice"
    );
    assert_eq!(fixture.show(KEY)["state"], "open");
    assert_eq!(
        fs::read_to_string(root.join("sent"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let pending = || {
        watchdog_request(
            &py,
            &fixture,
            "router",
            &json!({"delivery":{"pending_after":0}}),
        )
        .unwrap()
    };
    assert_eq!(pending()["pending"][0]["notice"]["key"], KEY);
    run().unwrap();
    assert_eq!(pending()["pending"], json!([]));
    run().unwrap();
    let sent = fs::read_to_string(root.join("sent")).unwrap();
    assert_eq!(sent.lines().count(), 2, "{sent}");
    assert!(
        sent.lines().all(|line| line.contains("was released")),
        "{sent}"
    );
    let attempts = fs::read_to_string(root.join("attempts")).unwrap();
    let attempts: Vec<_> = attempts.lines().collect();
    assert_eq!(attempts.len(), 3, "{attempts:?}");
    assert_eq!(attempts[1], attempts[2]);

    let epoch = release_candidate(&py, &fixture);
    keeper.drop_release_reply.set(true);
    assert_eq!(
        run().unwrap_err(),
        "fixture lost the committed release reply"
    );
    assert_eq!(fixture.show(KEY)["state"], "open");
    assert_eq!(pending()["pending"][0]["notice"]["epoch"], epoch);
    assert_eq!(fs::read_to_string(root.join("sent")).unwrap(), sent);
    run().unwrap();
    assert_eq!(pending()["pending"], json!([]));
    let recovered = fs::read_to_string(root.join("sent")).unwrap();
    assert_eq!(recovered.lines().count(), 4, "{recovered}");
    run().unwrap();
    assert_eq!(fs::read_to_string(root.join("sent")).unwrap(), recovered);

    release_candidate(&py, &fixture);
    keeper.drop_release_reply.set(true);
    assert!(run().is_err());
    assert_eq!(pending()["pending"].as_array().unwrap().len(), 1);
    clock(&py, &fixture)
        .set("return_value", &py.json(&(START + 32 * 3600)).unwrap())
        .unwrap();
    assert_eq!(pending()["pending"], json!([]));
    run().unwrap();
    assert_eq!(fs::read_to_string(root.join("sent")).unwrap(), recovered);
}
