use super::*;
use serde_json::json;
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};

/// The claim rows of one fixture Keeper, shared by every host that talks to it, and the keys
/// whose lease has ended without the Keeper having freed them.
#[derive(Default)]
struct Rows(BTreeMap<String, (bool, u64, String)>, BTreeSet<String>);

/// One host's login at the fixture Keeper, with the verbs the guard sends.
fn host(rows: &Arc<Mutex<Rows>>, login: &str) -> Call {
    let (rows, login) = (rows.clone(), login.to_owned());
    Arc::new(move |verb| {
        let mut rows = rows.lock().unwrap();
        let lease = |lapsed: bool| {
            if lapsed {
                "2020-01-01T00:00:00Z"
            } else {
                "2030-01-01T00:00:00Z"
            }
        };
        Ok(match verb {
            Verb::Claim(key) => {
                let row = rows.0.entry(key.to_owned()).or_default();
                if row.0 {
                    json!({"error":"conflict","msg":format!("{key} already claimed")})
                } else {
                    *row = (true, row.1 + 1, login.clone());
                    let epoch = row.1;
                    rows.1.remove(key);
                    json!({"key":key,"epoch":epoch,"lease_until":lease(false)})
                }
            }
            Verb::Show(key) => match rows.0.get(key) {
                Some((true, epoch, holder)) => json!({"state":"claimed","epoch":epoch,
                    "claimed_by":holder,"lease_until":lease(rows.1.contains(key))}),
                _ => json!({"state":"open"}),
            },
            Verb::Release(key, epoch) => {
                let row = rows.0.get_mut(key).unwrap();
                assert_eq!(row.1, epoch, "a release names its own claim");
                row.0 = false;
                json!({"key":key})
            }
        })
    })
}

/// An ordinary or fleet spawner cannot start without an acknowledged grant.
#[test]
fn spawner_admission_requires_a_grant_even_with_an_override() {
    for (error, msg) in [
        ("bad_state", "not open"),
        ("not_found", "missing"),
        ("conflict", "demo:A already claimed"),
    ] {
        let call: Call = Arc::new(move |verb| {
            Ok(match verb {
                Verb::Claim(_) => json!({"error":error,"msg":msg,"requires_run_grant":true}),
                _ => json!({}),
            })
        });
        assert!(take(call, &["demo:A".into()], &Held::default(), true).is_err());
    }
}

/// An HTTP acknowledgment without the released key must leave the epoch recoverable.
#[test]
fn raw_release_reply_keeps_the_saved_epoch() {
    let root = tempfile::tempdir().unwrap();
    let call: Call = Arc::new(|verb| {
        Ok(match verb {
            Verb::Claim(_) => json!({"epoch":7}),
            _ => json!({"raw":"unacknowledged"}),
        })
    });
    let mut record = json!({"run_id":"run-fixture"});
    let card = json!({"lane_admitted":true,"item_keys":["demo:A"]});
    drop(for_run(Some(call), root.path(), &card, &mut record, BTreeMap::new()).unwrap());
    assert_eq!(
        read_json(&root.path().join(FILE)).unwrap(),
        json!({"demo:A":7})
    );
}

/// A claimed item past its lease cannot supply a parent scope grant.
#[test]
fn expired_parent_lease_cannot_grant_scope() {
    let item = json!({"state":"claimed","claimed_by":"fixture-parent",
        "claim_run_id":"run-parent","lease_until":"2020-01-01T00:00:00Z"});
    assert!(!parent_holds(&item, "fixture-parent", Some("run-parent")).unwrap());
}

fn claimed(rows: &Arc<Mutex<Rows>>, key: &str) -> bool {
    rows.lock().unwrap().0.get(key).is_some_and(|row| row.0)
}

/// Claim for a launch that holds no claim yet and asks for no override.
fn fresh(call: Call, keys: &[&str]) -> Result<(Claims, bool), Refusal> {
    let keys: Vec<String> = keys.iter().map(|key| (*key).to_owned()).collect();
    take(call, &keys, &Held::default(), false)
}

#[test]
fn two_hosts_claim_one_key_second_is_refused_naming_the_claim_holder() {
    let rows = Arc::default();
    let (first, _) = fresh(host(&rows, "fixture-a"), &["demo:K"]).unwrap();
    let error = fresh(host(&rows, "fixture-b"), &["demo:K"]).unwrap_err();
    assert_eq!(error.code, "lane_collision");
    assert!(
        error.message.contains("demo:K")
            && error.message.contains("claim of fixture-a")
            && error.message.contains("epoch 1")
            && error.message.contains("2030-01-01T00:00:00Z"),
        "{}",
        error.message
    );
    drop(first);
    assert!(fresh(host(&rows, "fixture-b"), &["demo:K"]).is_ok());
}

#[test]
fn keeper_unreachable_refuses_without_override() {
    let down: Call = Arc::new(|_| Err("keeper unreachable".into()));
    // An unknown answer is never an admission, with or without a reason.
    for override_requested in [false, true] {
        let error = take(
            down.clone(),
            &["demo:K".into()],
            &Held::default(),
            override_requested,
        )
        .unwrap_err();
        assert_eq!(error.code, "keeper_claim_unknown", "{}", error.message);
    }
}

#[test]
fn claim_released_on_failed_launch() {
    let rows = Arc::default();
    let (other, _) = fresh(host(&rows, "fixture-b"), &["demo:TAKEN"]).unwrap();
    // A refusal releases what this launch had already claimed.
    fresh(host(&rows, "fixture-a"), &["demo:FREE", "demo:TAKEN"]).unwrap_err();
    assert!(!claimed(&rows, "demo:FREE"));
    assert!(claimed(&rows, "demo:TAKEN"));
    // A launch that fails after its claims drops them; one that runs keeps them.
    drop(fresh(host(&rows, "fixture-a"), &["demo:FREE"]).unwrap());
    assert!(!claimed(&rows, "demo:FREE"));
    fresh(host(&rows, "fixture-a"), &["demo:FREE"])
        .unwrap()
        .0
        .keep();
    assert!(claimed(&rows, "demo:FREE"));
    drop(other);
}

#[test]
fn claim_lease_expires_after_crash() {
    let rows: Arc<Mutex<Rows>> = Arc::default();
    let (crashed, _) = fresh(host(&rows, "fixture-a"), &["demo:K"]).unwrap();
    std::mem::forget(crashed);
    assert!(fresh(host(&rows, "fixture-b"), &["demo:K"]).is_err());
    // The Keeper frees an expired lease; this side keeps nothing that could outlast it.
    rows.lock().unwrap().0.get_mut("demo:K").unwrap().0 = false;
    assert!(fresh(host(&rows, "fixture-b"), &["demo:K"]).is_ok());
}

#[test]
fn a_presented_claim_is_adopted_and_stays_with_its_owner() {
    let rows = Arc::default();
    let (owner, _) = fresh(host(&rows, "fixture-feeder"), &["demo:K"]).unwrap();
    owner.keep();
    let held = Held {
        presented: BTreeMap::from([("demo:K".into(), 1)]),
        ..Held::default()
    };
    let (claims, overridden) =
        take(host(&rows, "fixture-a"), &["demo:K".into()], &held, false).unwrap();
    assert!(!overridden);
    drop(claims);
    assert!(claimed(&rows, "demo:K"));
    // A claim of an earlier epoch is not the live one.
    let stale = Held {
        presented: BTreeMap::from([("demo:K".into(), 7)]),
        ..Held::default()
    };
    assert!(take(host(&rows, "fixture-a"), &["demo:K".into()], &stale, false).is_err());
}

#[test]
fn second_host_cannot_start_with_the_epoch_of_another_run() {
    let key = "demo:K";
    let card = json!({
        "lane_admitted":true,"item_keys":[key],"claim_epochs":{key:1},
        "lane_override_reason":"fixture parallel lane"
    });
    let second_host = tempfile::tempdir().unwrap();
    for (binding, run) in [
        (json!("run-first"), "run-second"),
        (Value::Null, "run-second"),
        (json!("run-first"), "run-first"),
    ] {
        let call: Call = Arc::new(move |verb| {
            assert!(matches!(verb, Verb::Show("demo:K")));
            Ok(json!({"key":key,"state":"claimed","epoch":1,
                "claimed_by":"fixture-spawner","claim_run_id":binding,
                "lease_until":"2099-01-01T00:00:00Z"}))
        });
        let mut record = json!({"run_id":run});
        let start = for_run(
            Some(call),
            second_host.path(),
            &card,
            &mut record,
            BTreeMap::new(),
        );
        if run == "run-first" {
            assert!(start.unwrap().epochs().is_empty());
        } else {
            assert!(start.unwrap_err().contains("claim run binding"));
        }
    }
}

#[test]
fn a_lapsed_claim_is_not_adopted() {
    let rows: Arc<Mutex<Rows>> = Arc::default();
    let (owner, _) = fresh(host(&rows, "fixture-a"), &["demo:K"]).unwrap();
    owner.keep();
    rows.lock().unwrap().1.insert("demo:K".into());
    let held = |epochs: BTreeMap<String, u64>, own| Held {
        presented: if own { BTreeMap::new() } else { epochs.clone() },
        own: if own { epochs } else { BTreeMap::new() },
        ..Held::default()
    };
    let keys = ["demo:K".to_owned()];
    // A launcher's lapsed claim is not the guard's to give back.
    let presented = held(BTreeMap::from([("demo:K".into(), 1)]), false);
    let error = take(host(&rows, "fixture-a"), &keys, &presented, false).unwrap_err();
    assert_eq!(error.code, "lane_collision", "{}", error.message);
    assert!(claimed(&rows, "demo:K"));
    // This run's own lapsed claim is given back and taken again with a fresh lease.
    let own = held(BTreeMap::from([("demo:K".into(), 1)]), true);
    let (claims, _) = take(host(&rows, "fixture-a"), &keys, &own, false).unwrap();
    assert_eq!(claims.epochs().get("demo:K"), Some(&2));
}

#[test]
fn a_parent_claim_admits_only_its_own_key_while_it_is_held_and_leased() {
    let rows: Arc<Mutex<Rows>> = Arc::default();
    let (parent, _) = fresh(host(&rows, "fixture-parent"), &["demo:K"]).unwrap();
    parent.keep();
    let take_as = |principal: &str| {
        let held = Held {
            parent: BTreeMap::from([("demo:K".into(), principal.into())]),
            ..Held::default()
        };
        take(host(&rows, "fixture-a"), &["demo:K".into()], &held, false)
    };
    drop(take_as("fixture-parent").unwrap());
    assert!(claimed(&rows, "demo:K"), "the parent keeps its claim");
    assert!(take_as("fixture-other").is_err());
    rows.lock().unwrap().1.insert("demo:K".into());
    assert!(take_as("fixture-parent").is_err());
    // A key the parent no longer holds is claimed like any other.
    rows.lock().unwrap().0.get_mut("demo:K").unwrap().0 = false;
    let (claims, _) = take_as("fixture-parent").unwrap();
    assert_eq!(claims.epochs().get("demo:K"), Some(&2));
}

/// Reuse checks the parent's run and fences saved epochs to the resuming run.
#[test]
fn scope_claim_reuse_checks_the_run_at_the_right_epoch() {
    for (saved, binding, accepted) in [
        (false, Some("run-other"), false),
        (false, Some("run-parent"), true),
        (true, Some("run-other"), false),
    ] {
        let call: Call = Arc::new(move |verb| {
            assert!(matches!(verb, Verb::Show("demo:K")));
            Ok(
                json!({"state":"claimed","epoch":7,"claimed_by":"fixture-spawner",
                "lease_until":"2099-01-01T00:00:00Z","claim_run_id":binding}),
            )
        });
        let held = Held {
            run_id: Some("run-child".into()),
            parent_run_id: Some("run-parent".into()),
            parent: BTreeMap::from([("demo:K".into(), "fixture-spawner".into())]),
            own: saved.then(|| ("demo:K".into(), 7)).into_iter().collect(),
            ..Held::default()
        };
        let result = take(call, &["demo:K".into()], &held, false);
        if accepted {
            assert!(result.unwrap().0.epochs().is_empty());
        } else {
            let error = result.unwrap_err();
            assert!(
                error.message.contains("claim run binding"),
                "{}",
                error.message
            );
        }
    }
}

#[test]
fn a_started_claim_is_released_only_on_request() {
    let rows = Arc::default();
    let start = || {
        let (mut claims, _) = fresh(host(&rows, "fixture-a"), &["demo:K"]).unwrap();
        claims.started();
        claims
    };
    start().release();
    assert!(!claimed(&rows, "demo:K"));
    drop(start());
    assert!(claimed(&rows, "demo:K"));
}

#[test]
fn a_deliberate_override_starts_beside_the_holder_without_its_claim() {
    let rows = Arc::default();
    let (holder, _) = fresh(host(&rows, "fixture-a"), &["demo:K"]).unwrap();
    let (claims, overridden) = take(
        host(&rows, "fixture-b"),
        &["demo:K".into()],
        &Held::default(),
        true,
    )
    .unwrap();
    assert!(overridden);
    drop(claims);
    assert!(claimed(&rows, "demo:K"), "the holder keeps its claim");
    drop(holder);
}

#[test]
fn a_key_the_keeper_cannot_claim_starts_unclaimed_and_other_refusals_refuse() {
    let answer = |error: &'static str| -> Call {
        Arc::new(move |_| Ok(json!({"error":error,"msg":"fixture"})))
    };
    for error in ["bad_state", "not_found"] {
        let (claims, overridden) = fresh(answer(error), &["demo:K"]).unwrap();
        assert!(!overridden && claims.epochs().is_empty());
    }
    for error in ["forbidden", "locked", "internal"] {
        let refusal = fresh(answer(error), &["demo:K"]).unwrap_err();
        assert_eq!(refusal.code, "keeper_claim_refused", "{error}");
    }
    let empty: Call = Arc::new(|_| Ok(json!({})));
    assert_eq!(
        fresh(empty, &["demo:K"]).unwrap_err().code,
        "keeper_claim_unknown"
    );
}

#[test]
fn a_stopped_run_keeps_its_claim_for_its_resume_and_an_ended_one_releases_it() {
    let rows = Arc::default();
    let directory = tempfile::tempdir().unwrap();
    let card = json!({"lane_admitted":true,"item_keys":["demo:K"]});
    let start = |record: &mut Value| {
        for_run(
            Some(host(&rows, "fixture-a")),
            directory.path(),
            &card,
            record,
            BTreeMap::new(),
        )
        .unwrap()
    };
    let mut record = json!({});
    start(&mut record).end(&json!({"status":"stopped"}));
    assert!(claimed(&rows, "demo:K"));
    let claims = start(&mut record);
    assert_eq!(claims.epochs().get("demo:K"), Some(&1), "the same claim");
    claims.end(&json!({"status":"completed"}));
    assert!(!claimed(&rows, "demo:K"));
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn a_run_uses_its_cards_claims_and_records_an_override_that_was_needed() {
    let rows = Arc::default();
    let (holder, _) = fresh(host(&rows, "fixture-a"), &["demo:K"]).unwrap();
    holder.keep();
    let directory = tempfile::tempdir().unwrap();
    let start = |extra: Value| {
        let mut card = json!({"lane_admitted":true,"item_keys":["demo:K"],
            "lane_override_reason":"deliberate second lane"});
        card.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let mut record = json!({});
        let claims = for_run(
            Some(host(&rows, "fixture-b")),
            directory.path(),
            &card,
            &mut record,
            BTreeMap::new(),
        )
        .unwrap();
        assert!(claims.epochs().is_empty());
        record
    };
    let presented = start(json!({"claim_epochs":{"demo:K":1}}));
    assert!(presented["lane_override"].is_null(), "nothing was lifted");
    assert_eq!(start(json!({}))["lane_override"], "deliberate second lane");
}

#[test]
fn a_run_no_guard_admitted_claims_nothing() {
    let rows = Arc::default();
    let directory = tempfile::tempdir().unwrap();
    let card = json!({"item_keys":["demo:K"]});
    let claims = for_run(
        Some(host(&rows, "fixture-a")),
        directory.path(),
        &card,
        &mut json!({}),
        BTreeMap::new(),
    )
    .unwrap();
    assert!(claims.epochs().is_empty() && !claimed(&rows, "demo:K"));
}

#[test]
fn claim_epochs_are_positive_integers_by_item_key() {
    assert!(presented(&Value::Null).unwrap().is_empty());
    assert_eq!(
        presented(&json!({"demo:demo:K":3})).unwrap(),
        BTreeMap::from([("demo:K".into(), 3)])
    );
    for invalid in [json!([1]), json!({"demo:K":0}), json!({"demo:K":"3"})] {
        assert_eq!(presented(&invalid).unwrap_err().code, "batch_input");
    }
}
