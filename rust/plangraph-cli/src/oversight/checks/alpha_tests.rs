use super::*;

#[test]
fn reports_a_head_and_writer_places_after_fifteen_minutes() {
    let row = json!({"writer": "abc", "before": "def", "state": "conflict", "at": 100});
    assert!(
        head_alarm(&row, 999).is_some(),
        "the merge conflict is an immediate finding"
    );
    let row = json!({"writer": "abc", "state": "pending", "at": 100});
    assert!(head_alarm(&row, 999).is_none());
    let alarm = head_alarm(&row, 1060).unwrap();
    assert!(alarm.summary.contains("16 min"));
    let row = json!({"since":100,"at":1060,"ready":true,"free":2});
    let alarm = idle_alarm(&row, 1060).unwrap();
    assert!(alarm.summary.contains("2 writer places"));
    assert!(
        idle_alarm(&row, 1500).is_none(),
        "the capacity sample is stale"
    );
}

/// A continuously unused ready worker is visible while another worker is at capacity.
#[test]
fn ready_idle_host_is_reported_after_thirty_minutes_of_imbalance() {
    let row = json!({"since":100,"at":1899,"ready":true,"free":6,"host":"fixture-a","loaded_host":"fixture-b"});
    assert!(idle_alarm(&row, 1899).is_none());
    let mut row = row;
    row["at"] = json!(1900);
    let alarm = idle_alarm(&row, 1900).unwrap();
    assert_eq!(alarm.subject, "writer-places:fixture-a");
    assert!(alarm.summary.contains("fixture-b"), "{}", alarm.summary);
}
