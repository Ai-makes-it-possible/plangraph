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

#[test]
fn a_trial_tick_stores_one_pick_with_its_wish() {
    let feeder = trial_feeder();
    let result = trial(&feeder);
    assert_eq!(result["decision"], "would_spawn", "{result}");
    assert_eq!(result["waiting_pick"]["wish"], WISH, "{result}");
    let readback = feeder
        .feed_command()
        .args(FIXED_FACTS)
        .arg("--readback")
        .output()
        .unwrap();
    assert!(readback.status.success(), "{readback:?}");
    let row: Value = serde_json::from_slice(&readback.stdout).unwrap();
    assert_eq!(row["waiting_pick"]["wish"], "WISH-TRIAL-WRITER", "{row}");
    assert_eq!(row["waiting_pick"]["items"], json!(["plangraph:AAA-1"]));
    assert!(row["waiting_pick"]["id"].is_string());
    assert!(!feeder.at("spawns").exists());
    assert!(!feeder.at("claims").exists());
}

const REVISION: &str = "2026-01-01T00:00:00Z";
const WISH: &str = "WISH-TRIAL-WRITER";
const SPAWNER_STATE: &str = ".local/state/plangraph";

/// Set up the checkout policy, house rules, and inventory for a trial pick.
fn trial_feeder() -> Feeder {
    let feeder = Feeder::new(HOST);
    let repo = feeder.at("");
    let remote = pg_worker_core::git_test_support::command(&repo)
        .args([
            "remote",
            "add",
            "origin",
            "https://example.invalid/demo/project",
        ])
        .status()
        .unwrap();
    assert!(remote.success());
    fs::create_dir_all(feeder.at("deploy/feeder")).unwrap();
    feeder.write(
        "deploy/feeder/policy.toml",
        fs::read(feeder.at("policy.toml")).unwrap(),
    );
    feeder.write(
        "deploy/feeder/house-rules.md",
        fs::read(feeder.at("rules.md")).unwrap(),
    );
    inventory(&feeder, item());
    feeder
}

fn item() -> Value {
    json!({"key":"plangraph:AAA-1", "state":"open", "priority":20,
           "updated_at":REVISION, "note":format!("wish: \"{WISH}\"")})
}

fn inventory(feeder: &Feeder, row: Value) {
    let inventory = json!({"items":[row]}).to_string();
    feeder.write("ready.json", &inventory);
    feeder.write("snapshot.json", inventory);
}

fn trial(feeder: &Feeder) -> Value {
    let output = feeder
        .command()
        .args([
            "feed",
            "--once",
            "--live-facts",
            "--dry-run",
            "--record-shadow",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn pending(feeder: &Feeder) -> String {
    let row = trial(feeder);
    row["waiting_pick"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{row}"))
        .into()
}

fn start_pick(feeder: &Feeder, id: &str) -> (i32, Value) {
    let output = feeder
        .command()
        .args(["feed", "--once", "--start-pick", id])
        .env(
            "PLANGRAPH_BATCH_CI_CLASS_COMMAND",
            feeder.at("bin/ci-provider"),
        )
        .env(
            "PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND",
            feeder.at("bin/train-provider"),
        )
        .output()
        .unwrap();
    let row = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    (output.status.code().unwrap(), row)
}

fn refuses_pick(feeder: &Feeder, id: &str, reason: &str) {
    let (code, row) = start_pick(feeder, id);
    assert_eq!(code, 2, "{row}");
    assert_eq!(row["reason"], reason, "{row}");
    assert!(!feeder.at("spawns").exists(), "{row}");
    assert!(!feeder.at("claims").exists(), "{row}");
}

fn pick_path(id: &str) -> String {
    format!("{STATE}/runs/{id}/chain/pick.json")
}

#[test]
fn a_second_tick_keeps_the_waiting_pick() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    assert_eq!(pending(&feeder), id);
    assert_eq!(
        fs::read_dir(feeder.at(STATE).join("runs")).unwrap().count(),
        1
    );
    assert!(!feeder.at("spawns").exists());
    assert!(!feeder.at("claims").exists());
}

#[test]
fn an_expired_pick_is_not_started() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let path = pick_path(&id);
    let mut row: Value = serde_json::from_slice(&fs::read(feeder.at(&path)).unwrap()).unwrap();
    row["created"] = json!("2026-01-01T00:00:00Z");
    row["expires"] = json!("2026-01-01T01:00:00Z");
    feeder.write(&path, row.to_string());
    refuses_pick(&feeder, &id, "pick_expired");
    assert_ne!(pending(&feeder), id);
}

#[test]
fn a_changed_item_refuses_the_start() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let mut row = item();
    row["updated_at"] = json!("2026-01-02T00:00:00Z");
    inventory(&feeder, row);
    refuses_pick(&feeder, &id, "item_changed");
    assert_ne!(pending(&feeder), id);
}

#[test]
fn a_claimed_item_refuses_the_start() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let mut row = item();
    row["state"] = json!("claimed");
    row["updated_at"] = json!("2026-01-02T00:00:00Z");
    inventory(&feeder, row);
    refuses_pick(&feeder, &id, "item_claimed");
    assert!(trial(&feeder)["waiting_pick"].is_null());
}

#[test]
fn a_secret_item_is_never_picked() {
    let feeder = trial_feeder();
    let mut row = item();
    row["description"] = json!(format!("Bearer {}", ["fixture", "sensitive"].join("-")));
    inventory(&feeder, row);
    let row = trial(&feeder);
    assert!(row["waiting_pick"].is_null(), "{row}");
    assert!(!row.to_string().contains("fixture-sensitive"), "{row}");
    assert!(!feeder.at(&format!("{STATE}/runs")).exists());
}

#[test]
fn explicit_pick_refusals_name_the_gate() {
    let feeder = trial_feeder();
    refuses_pick(&feeder, "run-unknown", "unknown_pick");
    for (tag, reason) in [
        ("secrets", "touches_secrets"),
        ("auth", "touches_access"),
        ("network", "touches_network"),
        ("permissions", "touches_permissions"),
        ("live-step", "waits_for_owner"),
    ] {
        let feeder = trial_feeder();
        let id = pending(&feeder);
        feeder.write(
            "docs/specs/AAA-1.card.yaml",
            json!({"cards":{"AAA-1":{"write_set":["src/one.rs"],"risk_tags":[tag]}}}).to_string(),
        );
        refuses_pick(&feeder, &id, reason);
    }
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let mut row = item();
    row["operator"] = json!(1);
    inventory(&feeder, row);
    refuses_pick(&feeder, &id, "waits_for_owner");
}

#[test]
fn a_changed_brief_needs_a_new_pick() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    feeder.write("deploy/feeder/house-rules.md", "new instructions");
    refuses_pick(&feeder, &id, "pick_digest_changed");
}

#[test]
fn explicit_pick_still_checks_the_switch_quota_and_first_writer() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    feeder.write(".config/plangraph/feeder.off", "");
    refuses_pick(&feeder, &id, "kill_switch");
    fs::remove_file(feeder.at(".config/plangraph/feeder.off")).unwrap();

    feeder.write("quota-left", "1");
    refuses_pick(&feeder, &id, "provider_quota");
    fs::remove_file(feeder.at("quota-left")).unwrap();

    let policy_path = feeder.at("deploy/feeder/policy.toml");
    let policy = fs::read_to_string(&policy_path)
        .unwrap()
        .replace("fixture-writer = 1", "fixture-writer = 2");
    fs::write(policy_path, policy).unwrap();
    feeder.write(
        "runs.json",
        json!({"runs":[{"role":"implement","status":"running","run_id":"run-hand",
            "host":HOST,"writer_place_released":true}]})
        .to_string(),
    );
    refuses_pick(&feeder, &id, "canary_in_progress");
}

fn admission_row(feeder: &Feeder, id: &str, run: &str, computer: &str) -> Value {
    let input = fs::read(feeder.at(&format!("{STATE}/runs/{id}/pick-input.json"))).unwrap();
    let input: Value = serde_json::from_slice(&input).unwrap();
    json!({"schema":1,"batch_id":id,"writer_run_id":run,"repository":"demo/project",
        "items":[{"key":"plangraph:AAA-1","revision":REVISION}],
        "time":chrono::Utc::now(), "attempt":1, "state":"admitted",
        "claimant":"fixture","epochs":{"plangraph:AAA-1":11},
        "launch_claimed":["plangraph:AAA-1"],
        "computer":computer,"branch":"refs/heads/lane/feeder-aaa-1",
        "base_commit":input["card"]["base_ref"]})
}

fn fake_launcher(feeder: &Feeder, reply: &str) {
    feeder.script("python3", &format!(r#"
case "$*" in
    *'cli ps'*) /bin/cat "$HOME/runs.json" ;;
    *'cli runs'*)
        /bin/cat "$HOME/owner-pages.json" ;;
    *'cli spawn'*)
        [ -z "$PLANGRAPH_OVERFLOW_HOSTS" ] || exit 1
        for arg do
            case "$arg" in @*) /bin/cp "${{arg#@}}" "$HOME/card-at-spawn" ;; esac
        done
        printf 'spawn\n' >> "$HOME/spawns"
        {reply} ;;
    *fetch_snapshot_rows*)
        printf '[{{"provider":"codex","window_key":"w","remaining_percentage":80,"created_at":%s}}]' "$FIXTURE_TIME" ;;
    *) exit 1 ;;
esac
"#));
}

#[test]
fn the_named_pick_starts_once() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let run = "run-admitted";
    let dir = format!("{SPAWNER_STATE}/runs/{run}");
    fs::create_dir_all(feeder.at(&format!("{dir}/chain"))).unwrap();
    feeder.write(
        &format!("{dir}/chain/admission.json"),
        admission_row(&feeder, &id, run, HOST).to_string(),
    );
    fake_launcher(
        &feeder,
        r#"printf '{"run_id":"run-admitted","status":"running","role":"implement","host":"fixture-writer"}'"#,
    );
    let (code, row) = start_pick(&feeder, &id);
    assert_eq!(code, 0, "{row}");
    assert_eq!(row["run"]["run_id"], run);
    assert_eq!(row["run"]["pick_id"], id);
    let card: Value =
        serde_json::from_slice(&fs::read(feeder.at("card-at-spawn")).unwrap()).unwrap();
    let input =
        fs::read_to_string(feeder.at(format!("{STATE}/runs/{id}/pick-input.json").as_str()))
            .unwrap();
    let input: Value = serde_json::from_str(&input).unwrap();
    let typed = pg_worker_core::writer_batch_input::decode(input["brief"].as_str().unwrap())
        .expect("pick brief declares an exact roster")
        .unwrap();
    assert_eq!(typed.items.len(), 1);
    assert_eq!(typed.items[0].key, "plangraph:AAA-1");
    assert!(card["claim_epochs"].is_null());
    assert_eq!(card["batch_id"], id);
    assert_eq!(card["item_keys"], json!(["plangraph:AAA-1"]));
    assert_eq!(card["pick_digest"], row["run"]["pick_digest"]);
    assert_eq!(card["chain_pick"]["start_given_by"], "fixture");
    let receipt: Value =
        serde_json::from_slice(&fs::read(feeder.at(&format!("{dir}/chain/pick.json"))).unwrap())
            .unwrap();
    assert_eq!(receipt["batch_id"], id);
    assert_eq!(receipt["writer_run_id"], run);
    assert_eq!(start_pick(&feeder, &id), (0, row));
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
    assert!(!feeder.at("claims").exists());
}

#[test]
fn a_lost_answer_starts_no_second_run() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(&feeder, "exit 1");
    let (code, row) = start_pick(&feeder, &id);
    assert_eq!(code, 2, "{row}");
    assert_eq!(row["reason"], "pick_launch_outcome_unknown", "{row}");
    let run = "run-remote";
    let computer = "fixture-remote";
    let mut started: Value =
        serde_json::from_slice(&fs::read(feeder.at(pick_path(&id).as_str())).unwrap()).unwrap();
    started["writer_run_id"] = json!(run);
    started["attempt"] = json!(1);
    started["state"] = json!("picked");
    started["reason"] = json!("eligible batch selected by the feeder");
    feeder.write(
        "owner-pages.json",
        json!({"local":{"rows":[],"more":false},
        "hosts":{computer:{"rows":[{
            "run_id":run,"host":computer,"role":"implement","status":"completed",
            "chain":{"admission.json":admission_row(&feeder, &id, run, computer), "pick.json":started}
        }],"more":false}}})
        .to_string(),
    );
    let (code, answer) = start_pick(&feeder, &id);
    assert_eq!(code, 0, "{answer}");
    assert_eq!(answer["run"]["run_id"], run);
    assert_eq!(answer["run"]["computer"], computer);
    assert_eq!(answer["run"]["pick_id"], id);
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
    assert!(!feeder.at("claims").exists());
}
