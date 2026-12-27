use super::*;

/// A definitely unsent attempt does not authorize the next start.
#[test]
fn retry_has_its_own_authorization() {
    let state = tempfile::tempdir().unwrap();
    let at = 1_800_000_000;
    let created = now(at).unwrap();
    let mut saved = Saved {
        receipt: Receipt {
            common: Common {
                schema: chain_record::SCHEMA,
                batch_id: "run-pick".into(),
                writer_run_id: "run-pick".into(),
                repository: "demo/project".into(),
                items: vec![Item {
                    key: "demo:ONE".into(),
                    revision: "first".into(),
                }],
                time: created,
                attempt: 1,
                state: "picked".into(),
                reason: None,
            },
            detail: Pick {
                wish: json!("WISH-TRIAL"),
                card_digest: String::new(),
                brief_digest: String::new(),
                created,
                expires: created + Duration::hours(1),
                start_given_by: String::new(),
                item_start_digest: None,
                batch_steps_digest: None,
                previous_unstarted_run: None,
            },
        },
        input: Input {
            card: json!({}),
            brief: String::new(),
        },
    };
    write_receipt(state.path(), &saved.receipt).unwrap();
    let steps = json!({"batch_key":"run-pick"});
    saved
        .begin(state.path(), "first-giver", at + 1, &steps)
        .unwrap();
    saved.defer(state.path(), true, "kill_switch").unwrap();
    saved
        .begin(state.path(), "second-giver", at + 2, &steps)
        .unwrap();
    let receipt = saved.record_for_run("run-writer");
    assert_eq!(receipt.detail.start_given_by, "second-giver");
    assert_eq!(receipt.common.time, now(at + 2).unwrap());
}
