use super::*;

/// A partial account sample cannot hide a fresh exhausted window, from either source.
#[test]
fn dry_tick_refuses_fresh_low_windows_even_when_siblings_are_unusable() {
    let feeder = Feeder::new(HOST);
    let now = chrono::Utc::now().timestamp();
    for sibling in [
        json!({"provider":"codex","window_key":"week","created_at":now-20_000,"remaining_percentage":90}),
        json!({"provider":"codex","window_key":"week","created_at":now,"remaining_percentage":"unreadable"}),
    ] {
        let rows = json!([
            {"provider":"codex","window_key":"day","created_at":now,"remaining_percentage":9},
            sibling
        ]);
        for use_center in [false, true] {
            quota_output(&feeder, (!use_center).then_some(&rows));
            if use_center {
                feeder.write(
                    ".config/plangraph/quota-facts.json",
                    json!({"observed_at":now,"rows":rows}).to_string(),
                );
            }
            let (row, _) = dry(&mut feeder.feed_command(), FIXED_FACTS);
            assert_eq!(row["reason"], "provider_quota", "{row}");
            assert_eq!(row["notice_counts"]["quota_stale"], 1, "{row}");
        }
    }
}

/// A damaged leg store surfaces its own notice even with a usable quota snapshot.
#[test]
fn dry_tick_reports_unreadable_bookings() {
    let feeder = Feeder::new(HOST);
    feeder.write(".local/state/plangraph/leg-state.sqlite", "not a database");
    let (row, _) = dry(&mut feeder.feed_command(), FIXED_FACTS);
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(row["notice_counts"]["quota_booking_unreadable"], 1, "{row}");
}

/// Use the actual spawner CLI writer to build the Codex key fan-out and schema.
#[test]
fn dry_tick_reads_codex_booking_aliases_and_applies_recovery() {
    let feeder = Feeder::new(HOST);
    let state_home = feeder.at(".local/state");
    let book = |model: &str| {
        let output = test_python::command()
            .env("HOME", feeder.at(""))
            .env("XDG_STATE_HOME", &state_home)
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .args([
                "-m",
                "plangraph.spawner.cli",
                "quota-result",
                "--model",
                model,
                "--harness",
                "codex",
                "--error",
                "Error: usage limit reached.",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    book("gpt-6.2-sol-medium");
    let db = rusqlite::Connection::open(state_home.join("plangraph/leg-state.sqlite")).unwrap();
    let mut query = db
        .prepare("SELECT leg_key FROM leg_events WHERE source='harness-stderr' ORDER BY id")
        .unwrap();
    let keys = query
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(keys.iter().any(|key| key == "gpt-6.2-sol-medium"));
    assert!(keys.iter().any(|key| key.starts_with("omniroute/cx-")));
    assert!(!keys.iter().any(|key| key == "gpt-6.2-sol"));
    db.execute_batch(
        "CREATE TEMP TABLE original AS SELECT * FROM leg_events; DELETE FROM leg_events;",
    )
    .unwrap();
    let tick = || dry(&mut feeder.feed_command(), FIXED_FACTS).0;
    for key in keys {
        db.execute("DELETE FROM leg_events", []).unwrap();
        db.execute(
            "INSERT INTO leg_events SELECT * FROM original WHERE leg_key=?1",
            [&key],
        )
        .unwrap();
        assert_eq!(tick()["reason"], "provider_quota", "{key}");
    }
    db.execute("DELETE FROM leg_events", []).unwrap();
    book("gpt-6.2-sol");
    db.execute("DELETE FROM leg_events WHERE leg_key != 'gpt-6.2-sol'", [])
        .unwrap();
    assert_eq!(tick()["reason"], "provider_quota");
    let now = chrono::Utc::now().timestamp();
    for caller in ["leg-probe", "review-probe", "runner:gateway-response"] {
        db.execute_batch("DELETE FROM leg_events; INSERT INTO leg_events SELECT * FROM original;")
            .unwrap();
        let recovery = "gpt-6.2-sol-medium";
        db.execute(
            "INSERT INTO leg_events (leg_key, status, ts, caller, source)
             SELECT ?1, 200, max(ts), ?2, 'provider-probe' FROM leg_events",
            rusqlite::params![recovery, caller],
        )
        .unwrap();
        if caller == "runner:gateway-response" {
            assert_eq!(tick()["decision"], "would_spawn", "all aliases recovered");
        } else {
            assert_eq!(tick()["reason"], "provider_quota", "{caller}");
        }
    }

    db.execute("DELETE FROM leg_events", []).unwrap();
    book("gpt-6.2-sol");
    let recovery = "omniroute/cx-gpt-6.2-sol-high";
    db.execute(
        "INSERT INTO leg_events (leg_key, status, ts, caller, source)
         SELECT ?1, 0, max(ts), 'review-probe', 'quota-reprobe' FROM leg_events",
        [recovery],
    )
    .unwrap();
    // A second limit arrives while the quota probe is in flight.
    db.execute(
        "INSERT INTO leg_events (leg_key, status, ts, caller, source)
         SELECT 'gpt-6.2-sol', 429, max(ts), 'spawner:harness', 'harness-stderr' FROM leg_events",
        [],
    )
    .unwrap();
    let later_limit = db.last_insert_rowid();
    db.execute(
        "INSERT INTO leg_events (leg_key, status, ts, caller, source)
         SELECT ?1, 200, max(ts), 'review-probe', 'provider-probe' FROM leg_events",
        [recovery],
    )
    .unwrap();
    assert_eq!(tick()["reason"], "provider_quota", "reservation alone");
    assert_eq!(
        db.execute(
            "UPDATE leg_events SET source='recovered-harness-stderr'
             WHERE leg_key=?1 AND source='harness-stderr'",
            [recovery],
        )
        .unwrap(),
        1,
        "producer supplied the recovered model"
    );
    assert_eq!(
        tick()["reason"],
        "provider_quota",
        "limit arrived during probe"
    );
    db.execute("DELETE FROM leg_events WHERE id=?1", [later_limit])
        .unwrap();
    assert_eq!(
        tick()["decision"],
        "would_spawn",
        "verified alias recovered"
    );

    for (status, source, success, refused) in [
        (402, "provider-response", None, true),
        (429, "harness-stderr", Some("leg-probe"), true),
        (429, "harness-stderr", Some("review-probe"), true),
        (
            429,
            "harness-stderr",
            Some("runner:gateway-response"),
            false,
        ),
        (429, "recovered-provider-response", None, false),
        (429, "recovered-harness-stderr", None, false),
    ] {
        db.execute("DELETE FROM leg_events", []).unwrap();
        let harness = source.ends_with("harness-stderr");
        let caller = if harness {
            "spawner:harness"
        } else {
            "runner:gateway-response"
        };
        let at = now - 5;
        let cooldown = harness.then_some(600);
        let reset = cooldown.map(|seconds| at + seconds);
        db.execute("INSERT INTO leg_events VALUES (NULL,'gpt-6.2-sol',NULL,NULL,?1,'rate limit',?2,?3,?4,?5,?6)", rusqlite::params![status,cooldown,reset,at,caller,source]).unwrap();
        if let Some(caller) = success {
            db.execute("INSERT INTO leg_events VALUES (NULL,'gpt-6.2-sol',NULL,NULL,200,'',NULL,NULL,?1,?2,'provider-probe')", rusqlite::params![now-2,caller]).unwrap();
        }
        let row = tick();
        assert_eq!(
            row["reason"] == "provider_quota",
            refused,
            "{source} {success:?}: {row}"
        );
    }
    db.execute("DELETE FROM leg_events", []).unwrap();
    db.execute("INSERT INTO leg_events VALUES (NULL,'agy/gemini-test',NULL,NULL,429,'rate limit',NULL,NULL,?1,'spawner:harness','harness-stderr')", [now-5]).unwrap();
    assert_eq!(tick()["decision"], "would_spawn");
}

/// Scheduled ticks persist a host's totals while readback remains side effect free.
#[test]
fn dry_tick_counts_notices_across_recorded_ticks() {
    let feeder = Feeder::new(HOST);
    quota_output(&feeder, None);
    let args = [FIXED_FACTS, &["--record-shadow"]].concat();
    let state = feeder.at(STATE).join("notices.json");
    for count in 1..=2 {
        let (row, _) = dry(&mut feeder.feed_command(), &args);
        assert_eq!(row["notice_counts"]["quota_stale"], count, "{row}");
    }
    let before = fs::read(&state).unwrap();
    let (row, _) = dry(&mut feeder.feed_command(), FIXED_FACTS);
    assert_eq!(row["notice_counts"]["quota_stale"], 2, "{row}");
    assert_eq!(fs::read(state).unwrap(), before);
}

/// A limit booked more than six hours ago is unknown, whatever reset it names.
#[test]
fn stale_booking_with_future_reset_is_not_a_quota_refusal() {
    let feeder = Feeder::new(HOST);
    let db = booking_store(&feeder);
    let now = chrono::Utc::now().timestamp();
    for (age, refused) in [(7 * 3_600, false), (3_600, true)] {
        db.execute("DELETE FROM leg_events", []).unwrap();
        db.execute(
            "INSERT INTO leg_events (leg_key, status, reset_at, ts, caller, source)
             VALUES ('gpt-6.2-sol', 429, ?1, ?2, 'spawner:harness', 'harness-stderr')",
            rusqlite::params![now + 2 * 86_400, now - age],
        )
        .unwrap();
        let (row, _) = dry(&mut feeder.feed_command(), FIXED_FACTS);
        assert_eq!(row["reason"] == "provider_quota", refused, "{age}: {row}");
    }
}
