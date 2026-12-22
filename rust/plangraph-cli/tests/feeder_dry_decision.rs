#![cfg(target_os = "linux")]

#[allow(dead_code)]
mod feeder_safety_support;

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
    let db =
        rusqlite::Connection::open(feeder.at(".local/state/plangraph/leg-state.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE leg_events (id INTEGER PRIMARY KEY, leg_key TEXT, account TEXT, combo TEXT, status INTEGER, reset_at REAL, ts REAL, caller TEXT, source TEXT)").unwrap();
    for (status, reset_at, refused) in [
        (429, None, true),
        (402, Some(now + 600), true),
        (429, Some(now - 1), false),
    ] {
        db.execute("DELETE FROM leg_events", []).unwrap();
        db.execute("INSERT INTO leg_events VALUES (NULL, 'gpt-6.2-sol', NULL, NULL, ?1, ?2, ?3, 'fixture', 'provider-response')", rusqlite::params![status, reset_at, now - 2]).unwrap();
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
