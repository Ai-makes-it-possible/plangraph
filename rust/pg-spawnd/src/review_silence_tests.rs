use super::*;
use std::fs;

const NOW: f64 = 100_000.0;

/// A terminal review record, in either the legacy or native format.
fn silent(id: &str, ago: f64, leg: &str) -> Value {
    json!({"role":"review", "run_id":id, "status":"failed",
        "ended":NOW-ago, "reason":"no_verdict", "chosen_leg":{"id":leg}})
}

/// Exercise the same filter used by automatic review routing.
fn blocked(records: &[Value]) -> bool {
    let mut plan = json!({"legs":[{"id":"a"},{"id":"b"}],"first_leg":{"id":"a"}});
    super::suppress_silent(&mut plan, records, NOW);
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
    super::suppress_silent(&mut plan, &records, NOW + 24.0 * 3600.0 - 6.0);
    assert_eq!(plan["first_leg"]["id"], "b");
    plan = json!({"legs":[{"id":"a"},{"id":"b"}],"first_leg":{"id":"a"}});
    super::suppress_silent(&mut plan, &records, NOW + 24.0 * 3600.0 - 5.0);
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
    super::suppress_silent(&mut plan, &records, NOW);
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
        "seat_coverage":[{"leg":"a","covers":["claude"]}]}));
    // `b` is of the writer's own family, so `c` takes the seat and leads the retry order.
    assert_eq!(plan["review_seats"], json!([c]));
    assert_eq!(
        plan["seat_coverage"],
        json!([{"leg":"c","covers":["claude"]}])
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
        "seat_coverage":[{"leg":"a","covers":["claude"]},{"leg":"b","covers":["claude"]}]}),
    );
    assert_eq!(plan["review_seats"], json!([d, b]));
    assert_eq!(plan["seat_coverage"][0]["leg"], "d");
    assert_eq!(plan["seat_coverage"][1]["leg"], "b");
    // Without a third family the seat is dropped, never filled by the family of the other one.
    let plan = without_a(json!({"legs":[a, b, c], "first_leg":a, "review_seats":[a, b]}));
    assert_eq!(plan["review_seats"], json!([b]));
    assert_eq!(plan["first_leg"], b);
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
