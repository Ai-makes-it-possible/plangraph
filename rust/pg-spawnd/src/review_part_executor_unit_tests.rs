use super::*;

#[test]
fn launch_failure_count_resets_on_start_and_skips_refusals() {
    let mut count = 0;
    for outcome in [
        Some(false),
        Some(false),
        None,
        Some(false),
        Some(true),
        Some(false),
    ] {
        count = next_launch_failures(count, outcome);
    }
    assert_eq!(count, 2);
    assert_eq!(
        next_launch_failures(count, Some(false)),
        LAUNCH_FAILURE_LIMIT
    );
}

/// A later passing attempt cannot discard an earlier explicit negative chain vote.
#[test]
fn fix_bhxe_hedged_part_keeps_the_stricter_completed_verdict() {
    for negative in ["REQUEST_CHANGES", "FAIL"] {
        let state = tempfile::tempdir().unwrap();
        let attempts = [("run-negative", negative), ("run-pass", "PASS")]
            .into_iter()
            .enumerate()
            .map(|(index, (id, verdict))| {
            let path = state.path().join("runs").join(id).join("record.json");
            pg_worker_core::run::record_io::atomic_write_private(
                &path,
                &serde_json::to_vec(&json!({"run_id":id,"status":"completed","exit_code":0,
                    "chosen_leg":{"id":"claude-sonnet-5-5-high"},
                    "ended":index+1,"verdict":verdict,"stdout_tail":format!("VERDICT: {verdict}\n")}))
                .unwrap(),
            )
            .unwrap();
            Attempt {
                id: id.into(),
                dispatched: index as u64,
                failure: None,
                parameter_refused: false,
            }
            })
            .collect::<Vec<_>>();
        assert_eq!(
            inspect(state.path(), &attempts).0.unwrap().1["run_id"],
            "run-negative",
            "{negative}"
        );
    }
}

#[test]
fn missing_verdict_reseats_only_its_part() {
    let now = 10_000;
    assert!(needs_attempt(1, 3, None, now));
    assert!(!needs_attempt(1, 3, Some(now - HEDGE_SECONDS + 1), now));
    assert!(needs_attempt(1, 3, Some(now - HEDGE_SECONDS), now));
    assert!(!needs_attempt(3, 3, None, now));
    assert!(attempt::missing_scope(
        "Could not read the diff.\nVERDICT: REQUEST_CHANGES"
    ));
    assert!(!attempt::missing_scope(
        "HIGH src/lib.rs:1 - wrong caller\nVERDICT: REQUEST_CHANGES"
    ));
}
