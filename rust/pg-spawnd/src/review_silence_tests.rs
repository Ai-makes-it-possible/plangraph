use super::*;
use pg_worker_core::writer_families::{keeper_families, python_command};
use std::{collections::HashMap, fs, path::Path};

const NOW: f64 = 100_000.0;

/// A terminal review record, in either the legacy or native format.
fn silent(id: &str, ago: f64, leg: &str) -> Value {
    json!({"role":"review", "run_id":id, "status":"failed",
        "ended":NOW-ago, "reason":"no_verdict", "chosen_leg":{"id":leg}})
}

/// The keeper family table of this checkout, read as automatic routing reads it.
fn table(names: &[String]) -> Result<HashMap<String, String>, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    keeper_families(names, &|| python_command(Some(&root)))
}

/// Exercise the same filter used by automatic review routing.
fn blocked(records: &[Value]) -> bool {
    let mut plan = json!({"legs":[{"id":"a"},{"id":"b"}],"first_leg":{"id":"a"}});
    super::suppress_silent(&mut plan, records, NOW, table);
    plan["first_leg"]["id"] == "b"
}

/// Replaying an old run does not count it as another terminal outcome.
#[test]
fn review_silence_does_not_recount_a_retry_after_more_than_200_outcomes() {
    let first = silent("run-first", 300.0, "a");
    let mut records = vec![first.clone()];
    records.extend((0..205).map(|n| silent(&format!("run-other-{n}"), 200.0, "unrelated")));
    records.push(silent("run-second", 100.0, "a"));
    records.push(silent("run-distinct", 300.0, "a"));
    assert!(blocked(&records));
    records.pop();
    records.push(first);
    assert!(!blocked(&records));
}

/// A terminal write before the first route already has all earlier outcomes available.
#[test]
fn review_silence_reads_records_saved_before_first_route() {
    let state = tempfile::tempdir().unwrap();
    for n in 0..3 {
        let id = format!("run-{n}");
        let dir = state.path().join("runs").join(&id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("record.json"),
            silent(&id, 100.0 - f64::from(n), "a").to_string(),
        )
        .unwrap();
    }
    assert!(blocked(&crate::records::list_runs(state.path())));
}

/// Suppression uses its own 24-hour window and expires without a fresh silence.
#[test]
fn review_silence_counts_a_record_23_hours_old() {
    let records = [
        silent("run-one", 23.0 * 3600.0, "a"),
        silent("run-two", 10.0, "a"),
        silent("run-three", 5.0, "a"),
    ];
    assert!(blocked(&records));
    let outside = silent("run-one", 24.0 * 3600.0 + 5.0, "a");
    assert!(!blocked(&[outside, records[1].clone(), records[2].clone()]));
    let mut plan = json!({"legs":[{"id":"a"},{"id":"b"}],"first_leg":{"id":"a"}});
    super::suppress_silent(&mut plan, &records, NOW + 24.0 * 3600.0 - 6.0, table);
    assert_eq!(plan["first_leg"]["id"], "b");
    plan = json!({"legs":[{"id":"a"},{"id":"b"}],"first_leg":{"id":"a"}});
    super::suppress_silent(&mut plan, &records, NOW + 24.0 * 3600.0 - 5.0, table);
    assert_eq!(plan["first_leg"]["id"], "a");
}

/// A native integer attempt count falls back to the chosen leg.
#[test]
fn review_silence_accepts_integer_attempts() {
    let mut newest = silent("run-three", 5.0, "a");
    newest["attempts"] = json!(1);
    assert!(blocked(&[
        silent("run-one", 20.0, "a"),
        silent("run-two", 10.0, "a"),
        newest,
    ]));
}

/// Three silent runs of leg `a`, applied to `plan`.
fn without_a(mut plan: Value) -> Value {
    let records: Vec<_> = (1..=3)
        .map(|n| silent(&format!("run-{n}"), 100.0 * f64::from(n), "a"))
        .collect();
    super::suppress_silent(&mut plan, &records, NOW, table);
    plan
}

fn leg(id: &str, family: &str) -> Value {
    json!({"id":id, "family":family})
}

/// A suppressed sole seat goes to the next leg together with its coverage.
#[test]
fn review_silence_gives_a_sole_seat_to_the_next_leg() {
    let (a, b, c) = (leg("a", "fa"), leg("b", "claude"), leg("c", "fc"));
    let plan = without_a(json!({"legs":[a, b, c], "first_leg":a, "review_seats":[a],
        "seat_coverage":[{"leg":"a","covers":["anthropic"]}]}));
    // `b` is of the writer's own family, so `c` takes the seat and leads the retry order.
    assert_eq!(plan["review_seats"], json!([c]));
    assert_eq!(
        plan["seat_coverage"],
        json!([{"leg":"c","covers":["anthropic"]}])
    );
    assert_eq!(plan["first_leg"], c);
    assert_eq!(plan["legs"], json!([c, b]));
}

/// The other seat of a pair stays, and the new one brings a third family.
#[test]
fn review_silence_keeps_a_pair_of_two_families() {
    let (a, b, c, d) = (
        leg("a", "fa"),
        leg("b", "fb"),
        leg("c", "fb"),
        leg("d", "fd"),
    );
    let plan = without_a(
        json!({"legs":[a, b, c, d], "first_leg":a, "review_seats":[a, b],
        "seat_coverage":[{"leg":"a","covers":["anthropic"]},{"leg":"b","covers":["anthropic"]}]}),
    );
    assert_eq!(plan["review_seats"], json!([d, b]));
    assert_eq!(plan["seat_coverage"][0]["leg"], "d");
    assert_eq!(plan["seat_coverage"][1]["leg"], "b");
    // Without a third family the seat is dropped, never filled by the family of the other one.
    let plan = without_a(json!({"legs":[a, b, c], "first_leg":a, "review_seats":[a, b]}));
    assert_eq!(plan["review_seats"], json!([b]));
    assert_eq!(plan["first_leg"], b);
}

/// Legs carry raw family names; `gpt` and `openai` are one keeper family.
#[test]
fn review_silence_never_seats_one_keeper_family_twice() {
    let (a, b, c, d) = (
        leg("a", "fa"),
        leg("b", "openai"),
        leg("c", "gpt"),
        leg("d", "fd"),
    );
    let plan = without_a(json!({"legs":[a, b, c, d], "first_leg":a, "review_seats":[a, b]}));
    assert_eq!(plan["review_seats"], json!([d, b]));
}

/// Without the family table no leg can be shown to be of another family.
#[test]
fn review_silence_drops_the_seat_when_the_family_table_is_unreadable() {
    let (a, b, c) = (leg("a", "fa"), leg("b", "fb"), leg("c", "fc"));
    let mut plan = json!({"legs":[a, b, c], "first_leg":a, "review_seats":[a, b],
        "seat_coverage":[{"leg":"a","covers":["anthropic"]},{"leg":"b","covers":["anthropic"]}]});
    let records: Vec<_> = (1..=3)
        .map(|n| silent(&format!("run-{n}"), 100.0 * f64::from(n), "a"))
        .collect();
    let mut reads = 0;
    super::suppress_silent(&mut plan, &records, NOW, |_| {
        reads += 1;
        Err("unreadable".into())
    });
    assert_eq!(reads, 1);
    assert_eq!(plan["review_seats"], json!([b]));
    assert_eq!(
        plan["seat_coverage"],
        json!([{"leg":"b","covers":["anthropic"]}])
    );
    // A plan that omits no leg never reads the table.
    let mut healthy = json!({"legs":[b, c], "first_leg":b, "review_seats":[b]});
    super::suppress_silent(&mut healthy, &records, NOW, |_| panic!("read without need"));
    assert_eq!(healthy["review_seats"], json!([b]));
}

/// Only a smart alternate takes the seat of a plan that names them.
#[test]
fn review_silence_takes_a_smart_alternate() {
    let (a, b, c) = (leg("a", "fa"), leg("b", "fb"), leg("c", "fc"));
    let plan = without_a(json!({"legs":[a, b, c], "first_leg":a, "review_seats":[a],
        "smart_review_candidates":["a", "c"]}));
    assert_eq!(plan["review_seats"], json!([c]));
    assert_eq!(plan["smart_review_candidates"], json!(["c"]));
}
