use super::{
    boundaries::release_candidate, clock, watchdog, watchdog_fixture, watchdog_request, Fixture,
    KEY, START,
};
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, start_daemon_without_serving,
};
use crate::keeper_policy::refresh_preview::python::{
    batch::{invoke, method},
    MethodDef, Raw,
};
use serde_json::json;

/// A release-only policy opens the claim and creates no notice to send.
#[test]
fn claim_activity_watchdog_releases_without_alerts() {
    let Some(py) = interpreter_for(
        module_path!(),
        "claim_activity_watchdog_releases_without_alerts",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    watchdog_fixture(&py, &fixture, false);
    release_candidate(&py, &fixture);
    let digest = watchdog(&py, &fixture, "router", false).unwrap();
    assert_eq!(digest["idle_claims"][0]["action"], "released");
    assert_eq!(digest["idle_claims"][0]["alert"], false);
    assert_eq!(fixture.show(KEY)["state"], "open");
    let pending = watchdog_request(
        &py,
        &fixture,
        "router",
        &json!({"delivery":{"pending_after":0}}),
    )
    .unwrap();
    assert_eq!(pending["pending"], json!([]));
    assert_eq!(
        fixture.text_of(
            "SELECT CAST(COUNT(*) AS TEXT) FROM audit_log WHERE action='claim_watchdog_notice'"
        ),
        "0"
    );
}

/// Reproduce lifecycle transitions on the ledger with their production event shapes.
#[test]
fn claim_activity_review_returns_reopen_edits_and_bound_runs_reset_idle() {
    let Some(py) = interpreter_for(
        module_path!(),
        "claim_activity_review_returns_reopen_edits_and_bound_runs_reset_idle",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    watchdog_fixture(&py, &fixture, true);
    let clock = clock(&py, &fixture);
    let advance = |hours| {
        clock
            .set(
                "return_value",
                &py.json(&(START + hours * 3600_i64)).unwrap(),
            )
            .unwrap();
    };
    let mut epoch = fixture
        .call("claim", "lead", &[json!(KEY), json!(86_400)])
        .unwrap()["epoch"]
        .as_i64()
        .unwrap();
    fixture
        .call("set_priority", "router", &[json!(KEY), json!(10)])
        .unwrap();
    let renew = |epoch| {
        fixture
            .call("heartbeat", "lead", &[json!(KEY), json!(epoch)])
            .unwrap()
    };
    let append = |kind, payload| {
        fixture
            .store
            .method(
                "_append",
                &[
                    &fixture.principal("router"),
                    &py.text(KEY).unwrap(),
                    &py.text(kind).unwrap(),
                    &py.json(&payload).unwrap(),
                    &fixture.store.method("now", &[]).unwrap(),
                ],
            )
            .unwrap();
    };
    advance(3);
    assert_eq!(renew(epoch)["idle_hours"], 3.0);
    for (kind, hour) in [
        ("changes_requested", 10),
        ("review_withdrawn", 20),
        ("item_reopened", 30),
        ("item_defined", 40),
        ("legacy_state_set", 50),
        ("legacy_review_return", 60),
    ] {
        advance(hour - 7);
        if matches!(kind, "changes_requested" | "review_withdrawn") {
            append("submitted", json!({"epoch":epoch}));
        }
        advance(hour);
        if matches!(kind, "item_reopened" | "item_defined" | "legacy_state_set") {
            epoch += 1;
        }
        let payload = match kind {
            "item_defined" => json!({"new_epoch":epoch}),
            "item_reopened" | "legacy_state_set" => {
                json!({"state":"claimed","epoch":epoch,"claimed_by":"lead"})
            }
            "review_withdrawn" => {
                json!({"decision_id":"D-1","lease_until":"2027-03-01T00:00:00Z","epoch":epoch,"round":1})
            }
            _ => json!({"state":"claimed","epoch":epoch}),
        };
        if kind == "legacy_review_return" {
            advance(hour - 7);
            append(
                "legacy_state_set",
                json!({"state":"in_review","epoch":epoch,"claimed_by":"lead"}),
            );
            advance(hour);
            append("changes_requested", payload);
        } else {
            append(kind, payload);
        }
        fixture.sql(&format!("UPDATE items SET epoch={epoch}, lease_until='2027-03-01T00:00:00Z' WHERE key='demo:LAMPS'"));
        assert_eq!(
            watchdog(&py, &fixture, "router", false).unwrap()["idle_claims"],
            json!([]),
            "{kind}"
        );
        assert!(renew(epoch).get("idle_hours").is_none(), "{kind}");
        advance(hour + 3);
        assert_eq!(renew(epoch)["idle_hours"], 3.0, "{kind}");
    }
    let run = "fixture-run";
    let ts = chrono::DateTime::from_timestamp(START + 63 * 3600, 0)
        .unwrap()
        .to_rfc3339();
    fixture.sql(&format!("INSERT INTO run_tokens(id,token_sha256,key,project,epoch,role,run_id,created_at,expires_at) VALUES(1,'fixture','demo:LAMPS','demo',{epoch},'writer','{run}','{ts}','2027-03-01T00:00:00Z')"));
    append("evidence_added", json!({}));
    fixture.sql("UPDATE events SET role='worker', actor='run:fixture-run' WHERE key='demo:LAMPS' AND type='evidence_added'");
    assert!(renew(epoch).get("idle_hours").is_none());
    fixture.sql("UPDATE run_tokens SET epoch=epoch-1 WHERE id=1");
    assert_eq!(renew(epoch)["idle_hours"], 3.0);
}

static CHANGE: MethodDef = method(c"fixture_change_during_observation", change);

/// Make the decision read race with a Keeper update before returning its empty hold set.
unsafe extern "C" fn change(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, _| {
        let store = payload.tuple_at(0)?;
        let holder = payload.tuple_at(1)?;
        let epoch_change: bool = payload.tuple_at(2)?.decode_json()?;
        if epoch_change {
            store.attr("conn")?.method(
                "execute",
                &[&py.text("UPDATE items SET epoch=epoch+1 WHERE key='demo:LAMPS'")?],
            )?;
            store.attr("_item_cache")?.method("bump", &[])?;
        } else {
            store.method(
                "incident",
                &[&holder, &py.text(KEY)?, &py.text("Worked during the scan")?],
            )?;
        }
        py.dict().map(Some)
    })
}

/// A fresh incident or a changed epoch wins over the earlier watchdog observation.
#[test]
fn claim_activity_release_rechecks_work_and_epoch_after_the_scan() {
    let Some(py) = interpreter_for(
        module_path!(),
        "claim_activity_release_rechecks_work_and_epoch_after_the_scan",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    let decisions = watchdog_fixture(&py, &fixture, true);
    let clock = clock(&py, &fixture);
    let claim = fixture
        .call("claim", "lead", &[json!(KEY), json!(86_400)])
        .unwrap();
    fixture
        .call("set_priority", "router", &[json!(KEY), json!(10)])
        .unwrap();
    let holder = fixture.principal("lead");
    for (hour, epoch_change) in [(7, false), (14, true)] {
        clock
            .set(
                "return_value",
                &py.json(&(START + hour * 3600_i64)).unwrap(),
            )
            .unwrap();
        fixture
            .call("heartbeat", "lead", &[json!(KEY), claim["epoch"].clone()])
            .unwrap();
        let arg = py.json(&epoch_change).unwrap();
        let side_effect = py
            .scoped_callable(
                &CHANGE,
                &py.arguments(&[&fixture.store, &holder, &arg]).unwrap(),
            )
            .unwrap();
        super::origin::at_next_hold(&py, &decisions, &side_effect);
        assert_eq!(
            watchdog(&py, &fixture, "router", false).unwrap()["idle_claims"],
            json!([])
        );
        assert_eq!(fixture.show(KEY)["state"], "claimed");
    }
    assert_eq!(
        fixture.show(KEY)["epoch"].as_i64(),
        claim["epoch"].as_i64().map(|epoch| epoch + 1)
    );
    assert_eq!(fixture.text_of("SELECT CAST(COUNT(*) AS TEXT) FROM events WHERE key='demo:LAMPS' AND type='incident_appended'"), "1");
}

/// Give the fixture a second claimable lane with a path to a goal.
fn create_second_lane(fixture: &Fixture<'_>) {
    fixture.call("create_items", "router", &[json!([{
        "project":"demo","id":"SECOND","title":"Second",
        "done_criteria":"It lights.","description":"Why: dark.\nHow: fix it."
    }, {"project":"demo","id":"SECOND-GOAL","kind":"goal","title":"Second goal","depends_on":["SECOND"]}])]).unwrap();
}

/// Preserve the first release and its report when the second release fails.
#[test]
fn claim_activity_watchdog_reports_a_committed_release_and_a_later_failure() {
    let Some(py) = interpreter_for(
        module_path!(),
        "claim_activity_watchdog_reports_a_committed_release_and_a_later_failure",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    let clock = clock(&py, &fixture);
    watchdog_fixture(&py, &fixture, true);
    create_second_lane(&fixture);
    for key in [KEY, "demo:SECOND"] {
        let claim = fixture
            .call("claim", "lead", &[json!(key), json!(86_400)])
            .unwrap();
        fixture
            .call("set_priority", "router", &[json!(key), json!(10)])
            .unwrap();
        fixture
            .call("heartbeat", "lead", &[json!(key), claim["epoch"].clone()])
            .unwrap();
    }
    clock
        .set("return_value", &py.json(&(START + 7 * 3600)).unwrap())
        .unwrap();
    let builtins = py.module("builtins").unwrap();
    let failure = builtins.method("RuntimeError", &[]).unwrap();
    let sequence = py
        .arguments(&[&builtins.attr("None").unwrap(), &failure])
        .unwrap();
    let callback = py
        .module("unittest.mock")
        .unwrap()
        .attr("Mock")
        .unwrap()
        .call(&[], &[("side_effect", &sequence)])
        .unwrap();
    fixture.store.set("_record_claim_train", &callback).unwrap();
    let digest = watchdog(&py, &fixture, "router", false).unwrap();
    assert_eq!(digest["idle_claims"][0]["key"], KEY);
    assert_eq!(digest["idle_claims"][0]["action"], "released");
    assert_eq!(digest["idle_claims"][1]["key"], "demo:SECOND");
    assert_eq!(digest["idle_claims"][1]["action"], "check_failed");
    assert_eq!(fixture.show(KEY)["state"], "open");
    assert_eq!(fixture.show("demo:SECOND")["state"], "claimed");
}

/// A batch renews a legacy claim and a regular claim in the same transaction.
#[test]
fn claim_activity_legacy_batch_renews_every_claim() {
    let Some(py) = interpreter_for(
        module_path!(),
        "claim_activity_legacy_batch_renews_every_claim",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    start_daemon_without_serving(&py);
    clock(&py, &fixture);
    create_second_lane(&fixture);
    let first = fixture.call("claim", "lead", &[json!(KEY)]).unwrap();
    let second = fixture
        .call("claim", "lead", &[json!("demo:SECOND")])
        .unwrap();
    fixture.sql("UPDATE items SET lease_until=NULL WHERE key='demo:LAMPS'");
    let reply = fixture
        .call(
            "heartbeat_batch",
            "lead",
            &[json!([
                {"key":KEY,"epoch":first["epoch"]},
                {"key":"demo:SECOND","epoch":second["epoch"]}
            ])],
        )
        .unwrap();
    for row in reply["results"].as_array().unwrap() {
        assert!(row["lease_until"].is_string(), "{row}");
        assert_eq!(
            fixture.show(row["key"].as_str().unwrap())["lease_until"],
            row["lease_until"]
        );
    }
    assert_eq!(reply["results"].as_array().unwrap().len(), 2);
}
