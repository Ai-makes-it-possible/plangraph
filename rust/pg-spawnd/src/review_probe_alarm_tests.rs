use super::*;

/// Journal output redacts credential fragments that span more than one line.
#[test]
fn review_probe_diagnostics_use_whole_text_redaction() {
    let stderr = concat!(
        "starting probe\nAuthorization: Bearer\nsk-abcdefgh\nijklmnop\n",
        "quota status\nghp_abcdefgh\nijklmnopqrstuvwxyz0123 rejected by server\n",
        "quoted \"sk-abc\ndef\",\nfinished probe\n",
    );
    let mut journal = Vec::new();
    write_diagnostics(stderr.as_bytes(), &mut journal).unwrap();
    let journal = String::from_utf8(journal).unwrap();
    for hidden in ["ijklmnop", "ijklmnopqrstuvwxyz0123", "def\""] {
        assert!(!journal.contains(hidden));
    }
    assert!(journal.contains("starting probe"));
    assert!(journal.contains("rejected by server"));
    assert!(journal.contains("finished probe"));
}

/// A complete outage must repeat four times, with one notification until recovery.
#[test]
fn review_probe_alarm_counts_full_consecutive_sweeps() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let failed = json!({"ok":true,"probes":[
        {"ok":false,"skipped":"down"},{"ok":false,"skipped":"limited"}
    ]});
    let mixed = json!({"ok":false,"probes":[{"ok":false},{"ok":true}]});
    assert!(observe(state, &failed, (0, 0), 1.0).unwrap().is_empty());
    assert!(observe(state, &mixed, (0, 0), 2.0).unwrap().is_empty());
    for timestamp in [3.0, 4.0, 5.0] {
        assert!(observe(state, &failed, (0, 0), timestamp)
            .unwrap()
            .is_empty());
    }
    let sweep = state.join("alerts/review-probe-sweeps.json");
    let before = fs::read(&sweep).unwrap();
    for missing in [
        Value::Null,
        json!({"status":"refused"}),
        json!({"probes":[]}),
    ] {
        assert!(observe(state, &missing, (1, 1), 5.5).unwrap().is_empty());
        assert_eq!(fs::read(&sweep).unwrap(), before);
    }
    assert_eq!(observe(state, &failed, (0, 0), 6.0).unwrap(), [PROBE_CAUSE]);
    assert!(observe(state, &failed, (0, 0), 7.0).unwrap().is_empty());
    let path = state.join("alerts").join(format!("{PROBE_CAUSE}.json"));
    let alert: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(alert["count"], 4);
    assert!(observe(state, &Value::Null, (1, 1), 7.5)
        .unwrap()
        .is_empty());
    assert!(path.exists());
    let event = state
        .join("watchdog/outbox")
        .join(format!("{PROBE_CAUSE}.json"));
    let event: Value = serde_json::from_slice(&fs::read(event).unwrap()).unwrap();
    assert_eq!(event["recipient"], "routing");
    assert_eq!(event["rule"], PROBE_CAUSE);
    assert!(observe(state, &mixed, (0, 0), 8.0).unwrap().is_empty());
    assert!(!path.exists());
}

/// A nonempty all-refused day opens a launch alarm independently of the sweep.
#[test]
fn review_probe_alarm_counts_launch_refusals_in_the_trailing_day() {
    let time = DAY + 100.0;
    let row = |role: &str, status: &str, started: f64, dry: bool| json!({"role":role,"status":status,"started":started,"dry_run":dry,"review_launch":true});
    let records = [
        row("review", "refused", time, false),
        row("review", "refused", time - 400.0, false),
        json!({"role":"review","status":"limited","started":time}),
        json!({"role":"review","status":"failed","reason":"not_served_on_host","started":time}),
        json!({"role":"review","status":"failed","reason":"client_missing","started":time}),
        json!({"role":"review","status":"refused","placement":{"host":"fixture"},"started":time}),
        json!({"role":"review","status":"queued","placement":{"host":"fixture"},"started":time}),
        json!({"role":"review","status":"refused","placement":{"host":"fixture"},"started":time,"dry_run":true}),
        json!({"role":"review","status":"refused","started":time}),
        row("review", "completed", time - DAY, false),
        row("review", "completed", time - 100.0, true),
        row("review", "refused", time - 100.0, true),
        row("implement", "completed", time, false),
        row("review", "completed", time + 1.0, false),
    ];
    let counts = launches(records, time);
    assert_eq!(counts, (6, 6));
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let healthy = json!({"probes":[{"ok":true}]});
    assert_eq!(
        observe(state, &healthy, counts, time).unwrap(),
        [LAUNCH_CAUSE]
    );
    assert!(observe(state, &healthy, counts, time + 1.0)
        .unwrap()
        .is_empty());
    assert!(observe(state, &healthy, (0, 0), time + 1.5)
        .unwrap()
        .is_empty());
    assert!(observe(state, &Value::Null, (3, 2), time + 1.6)
        .unwrap()
        .is_empty());
    assert!(state
        .join("alerts")
        .join(format!("{LAUNCH_CAUSE}.json"))
        .exists());
    assert!(observe(state, &healthy, (3, 2), time + 2.0)
        .unwrap()
        .is_empty());
    assert_eq!(
        observe(state, &healthy, counts, time + 3.0).unwrap(),
        [LAUNCH_CAUSE]
    );
}
