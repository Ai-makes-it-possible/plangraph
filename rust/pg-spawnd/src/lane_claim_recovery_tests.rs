//! Durable reconciliation after two ambiguous outcomes and a failed multi-key admission.

use super::*;
use std::{fs, sync::Mutex};

const RUN: &str = "run-recovery";
const BOUND: &str = "demo:A";
const LATER: &str = "demo:B";

#[derive(Clone, Copy)]
enum Failure {
    ReleaseReplyLost,
    ReplyLostBeforeCommit,
    ReplyLostAfterCommit,
    LaterKey,
}

struct Keeper {
    epoch: u64,
    claimed: bool,
    failure: Option<Failure>,
    writes: Vec<(String, u64)>,
}

/// Enforce the bound Keeper contract, including missing replies. Release preserves the epoch.
fn keeper(state: Arc<Mutex<Keeper>>) -> Call {
    Arc::new(move |request| {
        let mut state = state.lock().unwrap();
        match request {
            Verb::Show(BOUND) if state.claimed => Ok(json!({"key":BOUND,"state":"claimed",
                "epoch":state.epoch,"claimed_by":"fixture-spawner","claim_run_id":RUN,
                "lease_until": if state.epoch == 9 {"2000-01-01T00:00:00Z"} else {"2099-01-01T00:00:00Z"}})),
            Verb::Show(BOUND) => Ok(json!({"key":BOUND,"state":"open","epoch":state.epoch})),
            Verb::Show(LATER) => {
                Ok(json!({"key":LATER,"state":"claimed","epoch":4,"claimed_by":"fixture-other"}))
            }
            Verb::Release(BOUND, epoch, Some(RUN)) => {
                assert!(state.claimed && state.epoch == epoch);
                state.claimed = false;
                state.writes.push(("release".into(), epoch));
                if matches!(state.failure, Some(Failure::ReleaseReplyLost)) {
                    state.failure = None;
                    return Err("fixture release reply lost".into());
                }
                Ok(json!({"key":BOUND}))
            }
            Verb::Claim(BOUND, Some(RUN)) => {
                assert!(!state.claimed);
                let epoch = state.epoch + 1;
                state.writes.push(("claim".into(), epoch));
                if matches!(state.failure, Some(Failure::ReplyLostBeforeCommit)) {
                    state.failure = None;
                    return Err("fixture claim reply lost".into());
                }
                state.epoch = epoch;
                state.claimed = true;
                if matches!(state.failure, Some(Failure::ReplyLostAfterCommit)) {
                    state.failure = None;
                    return Err("fixture claim reply lost".into());
                }
                Ok(json!({"key":BOUND,"epoch":epoch,"run_id":RUN}))
            }
            Verb::Claim(BOUND, None) => panic!("a bound retry dropped its run ID"),
            Verb::Claim(LATER, None) if state.failure.take().is_some() => {
                Ok(json!({"error":"conflict","msg":"demo:B already claimed"}))
            }
            Verb::Claim(LATER, None) => Ok(json!({"key":LATER,"epoch":5})),
            Verb::Release(LATER, 5, None) => Ok(json!({"key":LATER})),
            _ => panic!("unexpected Keeper request"),
        }
    })
}

#[test]
fn a_bound_retry_reconciles_an_open_item_or_its_committed_epoch() {
    for (failure, expected_epoch, expected_writes) in [
        (
            Failure::ReleaseReplyLost,
            10,
            vec![("release", 9), ("claim", 10)],
        ),
        (
            Failure::ReplyLostBeforeCommit,
            10,
            vec![("release", 9), ("claim", 10), ("claim", 10)],
        ),
        (
            Failure::ReplyLostAfterCommit,
            10,
            vec![("release", 9), ("claim", 10)],
        ),
        (
            Failure::LaterKey,
            11,
            vec![
                ("release", 9),
                ("claim", 10),
                ("release", 10),
                ("claim", 11),
            ],
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join(FILE), r#"{"demo:A":9}"#).unwrap();
        let keys = if matches!(failure, Failure::LaterKey) {
            vec![BOUND, LATER]
        } else {
            vec![BOUND]
        };
        let card = json!({"lane_admitted":true,"item_keys":keys});
        let keeper_state = Arc::new(Mutex::new(Keeper {
            epoch: 9,
            claimed: true,
            failure: Some(failure),
            writes: vec![],
        }));
        let attempt = || {
            for_run(
                Some(keeper(keeper_state.clone())),
                directory.path(),
                &card,
                &mut json!({"run_id":RUN}),
                BTreeMap::new(),
            )
        };
        assert!(attempt().is_err());
        let claims = attempt().unwrap();
        assert_eq!(claims.epochs().get(BOUND), Some(&expected_epoch));
        let writes = expected_writes
            .into_iter()
            .map(|(verb, epoch)| (verb.to_owned(), epoch))
            .collect::<Vec<_>>();
        assert_eq!(keeper_state.lock().unwrap().writes, writes);
        claims.end(&json!({"status":"completed"}));
        assert!(!keeper_state.lock().unwrap().claimed);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }
}
