#![cfg(target_os = "linux")]

#[allow(dead_code)]
mod feeder_safety_support;
#[path = "../../test_support/python.rs"]
mod test_python;

use feeder_safety_support::{Feeder, FIXED_FACTS, STATE};
use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::{json, Value};
use std::{fs, io, os::unix::process::CommandExt, process::Command};

const HOST: &str = "fixture-writer";

/// Read the public tick record and its accompanying diagnostic line.
fn dry(command: &mut Command, options: &[&str]) -> (Value, String) {
    let output = command.arg("--dry-run").args(options).output().unwrap();
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log}");
    (serde_json::from_slice(&output.stdout).unwrap(), log)
}

/// Supply quota adapter output independently of the run inventory.
fn quota_output(feeder: &Feeder, output: Option<&Value>) {
    let reply = output.map_or_else(|| "exit 1".into(), |rows| format!("printf '%s' '{rows}'"));
    write_private_executable(
        feeder.at("bin/python3"),
        format!("#!/bin/sh\ncase \"$*\" in\n*'cli ps'*) printf '{{\"runs\":[]}}' ;;\n*fetch_snapshot_rows*) {reply} ;;\n*) exit 1 ;;\nesac\n"),
    );
}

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

#[test]
fn dry_tick_applies_the_account_quota_decision_table() {
    let feeder = Feeder::new(HOST);
    let now = chrono::Utc::now().timestamp();
    let db = booking_store(&feeder);
    let reading = |account, window, percent: Value, at| {
        json!({"provider":"codex","connectionId":account,"windowKey":window,
               "remainingPct":percent,"createdAt":at})
    };
    let low_a = reading("a", "day", json!(0), now);
    let floor_a = reading("a", "day", json!(10), now);
    let floor_b = reading("b", "day", json!(10), now);
    let healthy_week_a = reading("a", "week", json!(80), now);
    let healthy_a = reading("a", "day", json!(80), now);
    let healthy_b = reading("b", "day", json!(90), now);
    let stale_a = reading("a", "week", json!(90), now - 20_000);
    let stale_b = reading("b", "day", json!(90), now - 20_000);
    let broken_a = reading("a", "week", json!("unreadable"), now);

    let native = "gpt-6.2-sol";
    let routed = "omniroute/cx-gpt-6.2-sol-high";
    let account = Some((native, Some("a"), None));
    let native_limit = Some((native, None, None));
    let combo = Some((routed, Some("a"), Some("alternate")));
    let other_leg = Some((routed, None, None));
    let cases = [
        (1, json!([healthy_a]), None, None, false, false),
        (2, json!([floor_a, healthy_week_a]), None, None, true, false),
        (3, json!([low_a, healthy_b]), None, None, false, false),
        (4, json!([low_a, floor_b]), None, None, true, false),
        (5, json!([stale_a]), None, None, false, true),
        (6, json!([]), None, None, false, true),
        (7, json!([low_a, stale_a]), None, None, true, true),
        (8, json!([low_a, stale_b]), None, None, true, true),
        (9, json!([healthy_a, broken_a]), None, None, false, true),
        (
            10,
            json!([low_a, stale_a, healthy_b]),
            None,
            None,
            false,
            true,
        ),
        (
            11,
            json!([healthy_a, healthy_b]),
            account,
            None,
            false,
            false,
        ),
        (12, json!([healthy_a, floor_b]), account, None, true, false),
        (13, json!([healthy_a]), combo, None, false, false),
        (14, json!([healthy_a]), other_leg, None, false, false),
        (15, json!([healthy_a]), native_limit, None, true, false),
        (16, json!([]), account, None, false, true),
        (17, json!([]), native_limit, None, true, true),
        (
            18,
            json!([healthy_a]),
            account,
            Some((Some("a"), None)),
            false,
            false,
        ),
        (
            19,
            json!([healthy_a]),
            account,
            Some((Some("b"), None)),
            true,
            false,
        ),
        (
            19,
            json!([healthy_a]),
            account,
            Some((Some("a"), Some("alternate"))),
            true,
            false,
        ),
    ];
    for (id, rows, limit, success, refused, notice) in cases {
        db.execute("DELETE FROM leg_events", []).unwrap();
        if let Some((model, account, combo)) = limit {
            db.execute(
                "INSERT INTO leg_events (leg_key, account, combo, status, body_excerpt, ts, caller, source)
                 VALUES (?1, ?2, ?3, 402, 'usage limit', ?4, 'runner:gateway-response', 'provider-response')",
                rusqlite::params![model, account, combo, now - 5],
            )
            .unwrap();
        }
        if let Some((account, combo)) = success {
            db.execute(
                "INSERT INTO leg_events (leg_key, account, combo, status, ts, caller, source)
                 VALUES (?1, ?2, ?3, 200, ?4, 'runner:gateway-response', 'provider-probe')",
                rusqlite::params![native, account, combo, now - 2],
            )
            .unwrap();
        }
        for center in [false, true] {
            let snapshot = ".config/plangraph/quota-facts.json";
            quota_output(&feeder, (!center).then_some(&rows));
            if center {
                feeder.write(snapshot, json!({"observed_at":now,"rows":rows}).to_string());
            } else if feeder.at(snapshot).is_file() {
                fs::remove_file(feeder.at(snapshot)).unwrap();
            }
            let (row, _) = dry(&mut feeder.feed_command(), FIXED_FACTS);
            let context = format!("case {id}, center={center}, recovery={success:?}: {row}");
            if refused {
                assert_eq!(row["reason"], "provider_quota", "{context}");
            } else {
                assert_eq!(row["decision"], "would_spawn", "{context}");
            }
            assert_eq!(
                row["notice_counts"]["quota_stale"].as_u64(),
                notice.then_some(1),
                "{context}"
            );
        }
    }
}

fn booking_store(feeder: &Feeder) -> rusqlite::Connection {
    let db =
        rusqlite::Connection::open(feeder.at(".local/state/plangraph/leg-state.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TABLE leg_events (
            id INTEGER PRIMARY KEY, leg_key TEXT, account TEXT, combo TEXT,
            status INTEGER, body_excerpt TEXT, retry_after_s REAL, reset_at REAL,
            ts REAL, caller TEXT, source TEXT)",
    )
    .unwrap();
    db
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

/// Unknown quota supplies a notice, and affirmative quota limits still stop the candidate.
#[test]
fn dry_tick_distinguishes_missing_quota_from_provider_limits() {
    let feeder = Feeder::new(HOST);
    let now = chrono::Utc::now().timestamp();
    let reading = |left: u8, age: i64, reset: i64| {
        json!([{
            "provider":"codex", "window_key":"week", "created_at":now-age,
            "remaining_percentage":left, "next_reset_at":now+reset,
        }])
    };
    let center = ".config/plangraph/quota-facts.json";
    for (local, center_text) in [
        (None, None),
        (None, Some("broken envelope")),
        (Some(reading(1, 20_000, -1)), None),
        (
            Some(json!([{"provider":"codex","window_key":"week","created_at":now}])),
            None,
        ),
    ] {
        quota_output(&feeder, local.as_ref());
        if let Some(text) = center_text {
            feeder.write(center, text);
        } else if feeder.at(center).exists() {
            fs::remove_file(feeder.at(center)).unwrap();
        }
        let (row, _) = dry(&mut feeder.feed_command(), FIXED_FACTS);
        assert_eq!(row["decision"], "would_spawn", "{row}");
        assert_eq!(row["notice_counts"]["quota_stale"], 1, "{row}");
        assert!(row["notices"][0]
            .as_str()
            .unwrap()
            .starts_with("quota_stale:"));
        assert!(!row["refusals"]
            .as_array()
            .unwrap()
            .contains(&json!("provider_quota")));
    }

    quota_output(&feeder, Some(&reading(9, 0, 600)));
    let (row, log) = dry(&mut feeder.feed_command(), FIXED_FACTS);
    assert_eq!(row["reason"], "provider_quota", "{row}");
    assert!(row["notices"].as_array().unwrap().is_empty());
    assert_eq!(
        row["first_refused"]["item_keys"],
        json!(["plangraph:AAA-1", "plangraph:AAA-2"])
    );
    assert!(log.contains("would start 0 keys: none; host=fixture-writer leg=native-codex; first refused plangraph:AAA-1, plangraph:AAA-2: provider_quota"), "{log}");

    quota_output(&feeder, None);
    let db = booking_store(&feeder);
    for (status, reset_at, refused) in [
        (429, None, true),
        (402, Some(now + 600), true),
        (429, Some(now - 1), false),
    ] {
        db.execute("DELETE FROM leg_events", []).unwrap();
        db.execute("INSERT INTO leg_events (leg_key,status,reset_at,ts,caller,source) VALUES ('gpt-6.2-sol', ?1, ?2, ?3, 'fixture', 'provider-response')", rusqlite::params![status, reset_at, now - 2]).unwrap();
        let (row, _) = dry(&mut feeder.feed_command(), FIXED_FACTS);
        assert_eq!(
            row["decision"],
            if refused { "refused" } else { "would_spawn" },
            "{row}"
        );
        if refused {
            assert_eq!(row["reason"], "provider_quota", "{row}");
        }
    }
}

/// A failed Windows interop probe leaves the WSL memory sample and its configured floor usable.
#[test]
fn dry_tick_falls_back_to_wsl_memory_on_a_failed_probe() {
    let feeder = Feeder::new(HOST);
    write_private_executable(feeder.at("bin/powershell.exe"), "#!/bin/sh\nexit 1\n");
    let (row, _) = dry(
        feeder.feed_command().env("WSL_INTEROP", "fixture"),
        &["--live-facts"],
    );
    assert_eq!(row["decision"], "would_spawn", "{row}");
    let capacity = &row["capacity"];
    assert!(capacity["free_ram_bytes"].as_u64().unwrap() > 0, "{row}");
    assert_eq!(capacity["free_ram_bytes"], capacity["wsl_free_ram_bytes"]);
    assert_eq!(row["notice_counts"]["windows_ram_live_probe"], 1, "{row}");
    assert_eq!(
        row["notices"][0],
        "windows_ram_live_probe: powershell.exe: command failed"
    );
}

/// The live path reaches fake spawn after a failed Windows probe with sufficient WSL RAM.
#[test]
fn live_tick_can_launch_after_the_windows_probe_fails() {
    let feeder = Feeder::new(HOST);
    write_private_executable(feeder.at("bin/powershell.exe"), "#!/bin/sh\nexit 1\n");
    let output = feeder
        .mechanical_command(&["--live-facts"])
        .env("WSL_INTEROP", "fixture")
        .env(
            "FIXTURE_RECEIPT",
            r#"{"status":"queued","run_id":"run-fixture"}"#,
        )
        .output()
        .unwrap();
    let row = feeder_safety_support::tick_row(&output);
    assert!(output.status.success(), "{row}");
    assert_eq!(row["decision"], "pending", "{row}");
    assert_eq!(row["notice_counts"]["windows_ram_live_probe"], 1, "{row}");
    assert_eq!(
        row["capacity"]["free_ram_bytes"],
        row["capacity"]["wsl_free_ram_bytes"]
    );
    assert!(feeder.at("spawns").is_file(), "{row}");
}

/// Affinity restricted to one CPU cannot shrink the kernel's CPU count used for placement.
#[test]
fn dry_tick_counts_host_cpus_outside_the_process_affinity() {
    let feeder = Feeder::new(HOST);
    let mut mask = unsafe { std::mem::zeroed::<libc::cpu_set_t>() };
    let size = std::mem::size_of_val(&mask);
    // SAFETY: `mask` is a writable cpu_set_t and size is its exact byte length.
    assert_eq!(unsafe { libc::sched_getaffinity(0, size, &mut mask) }, 0);
    let cpu = (0..libc::CPU_SETSIZE as usize)
        .find(|&cpu| unsafe { libc::CPU_ISSET(cpu, &mask) })
        .unwrap();
    let mut command = feeder.feed_command();
    let now = chrono::Utc::now().timestamp();
    feeder.write(
        "windows.json",
        json!({"at": now,"free_bytes":u64::MAX}).to_string(),
    );
    command.env("PLANGRAPH_WINDOWS_RAM_SAMPLE", feeder.at("windows.json"));
    // SAFETY: the child callback only updates its own affinity using a stack buffer.
    unsafe {
        libc::CPU_ZERO(&mut mask);
        libc::CPU_SET(cpu, &mut mask);
        command.pre_exec(move || {
            if libc::sched_setaffinity(0, size, &mask) == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        });
    }
    let (row, _) = dry(&mut command, &["--live-facts"]);
    let stat = fs::read_to_string("/proc/stat").unwrap();
    let count = stat
        .lines()
        .filter(|line| {
            line.strip_prefix("cpu")
                .and_then(|rest| rest.as_bytes().first())
                .is_some_and(u8::is_ascii_digit)
        })
        .count();
    assert_eq!(row["capacity"]["cpus"], count, "{row}");
}

/// A proposed batch and the next refused candidate are visible in the record and one log line.
#[test]
fn dry_tick_records_the_batch_and_first_refused_candidate() {
    let feeder = Feeder::new(HOST);
    feeder.write(
        "ready.json",
        json!({"items":[
            {"key":"plangraph:AAA-1","state":"open","priority":20},
            {"key":"plangraph:AAA-2","state":"open","priority":10},
            {"key":"plangraph:BBB-1","state":"open","priority":5},
        ]})
        .to_string(),
    );
    feeder.write(
        "docs/specs/BBB-1.card.yaml",
        r#"{"cards":{"BBB-1":{"write_set":["src/three.rs"]}}}"#,
    );
    feeder.write("docs/specs/BBB-1.md", "# BBB-1\n");
    let (row, log) = dry(
        &mut feeder.feed_command(),
        &[FIXED_FACTS, &["--record-shadow"]].concat(),
    );
    assert_eq!(
        row["would_start"][0]["item_keys"],
        json!(["plangraph:AAA-1", "plangraph:AAA-2"])
    );
    assert_eq!(row["would_start"][0]["host"], HOST);
    assert_eq!(row["would_start"][0]["leg"], "native-codex");
    let refused = json!({"item_keys":["plangraph:BBB-1"], "host":HOST, "leg":"native-codex", "reason":"canary_in_progress"});
    assert_eq!(row["first_refused"], refused, "{row}");
    let saved: Value =
        serde_json::from_slice(&fs::read(feeder.at(STATE).join("shadow.json")).unwrap()).unwrap();
    assert_eq!(saved[0]["first_refused"], refused);
    let lines: Vec<_> = log
        .lines()
        .filter(|line| line.starts_with("would start "))
        .collect();
    assert_eq!(lines, ["would start 2 keys: plangraph:AAA-1, plangraph:AAA-2; host=fixture-writer leg=native-codex; first refused plangraph:BBB-1: canary_in_progress"]);
    for file in ["claims", "releases", "spawns"] {
        assert!(!feeder.at(file).exists(), "{file}");
    }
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

#[path = "feeder_dry_decision/picks.rs"]
mod picks;
