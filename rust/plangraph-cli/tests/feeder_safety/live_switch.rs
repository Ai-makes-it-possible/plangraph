//! The public command launches only on the one host the owner's site setting names.
use super::feeder_safety_support::{tick_row, Feeder, FIXED_FACTS, JOURNAL, MARKER};
use serde_json::{json, Value};
use std::ffi::CString;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

const HOSTS: &str = ".config/plangraph/hosts.json";
const SITE: &str = ".config/plangraph/site.toml";
const GRANT: &str = "[feeder]\nlive_host = \"fixture-writer\"\nlive_decision = \"D-1234\"\n";
const QUEUED: &str = r#"{"status":"queued","run_id":"run-next"}"#;

/// A valid registry of the two fixture hosts, plus aliases for one of them.
fn registry(me: &str, aliased: &str, aliases: &[&str]) -> String {
    let hosts: Vec<_> = ["fixture-writer", "fixture-second"]
        .iter()
        .map(|id| {
            json!({"id":id,"aliases":if *id == aliased { aliases } else { &[] },
                "transport":"local","os":"linux","state_dir":"/fixture/state",
                "caps":{"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,
                    "mem_floor_mb":1},
                "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":1,
                "roles":["implement"],"repos":{}})
        })
        .collect();
    json!({"version":1,"self":me,"hosts":hosts}).to_string()
}

/// A host whose registry entry names itself and which holds the given site file.
fn host(name: &'static str, site: &str) -> Feeder {
    let feeder = Feeder::new(name);
    feeder.write(HOSTS, registry(name, name, &[]));
    feeder.write(SITE, site);
    feeder
}

/// Run one tick through the public command.
fn tick(feeder: &Feeder, extra: &[&str]) -> (i32, Value) {
    let out = feeder
        .feed_command()
        .args(FIXED_FACTS)
        .args(extra)
        .env("FIXTURE_RECEIPT", QUEUED)
        .output()
        .unwrap();
    assert!(!feeder.at("unexpected").exists(), "{out:?}");
    (out.status.code().unwrap(), tick_row(&out))
}

/// Require the dry-only refusal with no claim, start or tick record.
fn assert_held(feeder: &Feeder, failed: &[&str], case: &str) {
    let (code, row) = tick(feeder, &[]);
    assert_eq!(code, 2, "{case}: {row}");
    assert_eq!(row["reason"], "production_dry_only", "{case}: {row}");
    assert_eq!(row["refusals"], json!(["production_dry_only"]), "{case}");
    assert_eq!(row["failed_conditions"], json!(failed), "{case}: {row}");
    for file in ["claims", "releases", "spawns", JOURNAL] {
        assert!(!feeder.at(file).exists(), "{case}: {file}");
    }
}

#[test]
fn the_named_host_launches_and_records_the_decision() {
    let feeder = host("fixture-writer", GRANT);
    let (_, row) = tick(&feeder, &[]);
    assert_eq!(row["decision"], "pending", "{row}");
    assert_eq!(row["live_decision"], "D-1234", "{row}");
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
    assert_eq!(feeder.rows(JOURNAL), [row]);
}

#[test]
fn a_registry_alias_names_the_host() {
    let feeder = host("fixture-writer", &GRANT.replace("-writer\"", "-alias\""));
    feeder.write(
        HOSTS,
        registry("fixture-writer", "fixture-writer", &["fixture-alias"]),
    );
    let (_, row) = tick(&feeder, &[]);
    assert_eq!(row["decision"], "pending", "{row}");
}

#[test]
fn a_dotted_alias_of_another_host_does_not_name_this_one() {
    let feeder = host("fixture-writer", &GRANT.replace("-writer\"", "-writer.\""));
    feeder.write(
        HOSTS,
        registry("fixture-writer", "fixture-second", &["fixture-writer."]),
    );
    assert_held(&feeder, &["not_named_host"], "dotted alias");
}

#[test]
fn the_registry_is_the_one_the_site_file_names() {
    let site = format!("{GRANT}[paths]\nhosts = \"~/fleet.json\"\n");
    let feeder = host("fixture-writer", &site);
    fs::remove_file(feeder.at(HOSTS)).unwrap();
    feeder.write(
        "fleet.json",
        registry("fixture-writer", "fixture-writer", &[]),
    );
    let (_, row) = tick(&feeder, &[]);
    assert_eq!(row["decision"], "pending", "{row}");

    let feeder = host("fixture-writer", &site);
    feeder.write(
        "fleet.json",
        registry("fixture-second", "fixture-second", &[]),
    );
    assert_held(&feeder, &["not_named_host"], "stale default registry");
}

#[test]
fn a_second_host_with_the_same_site_file_does_not_launch() {
    assert_held(
        &host("fixture-second", GRANT),
        &["not_named_host"],
        "second host",
    );
}

#[test]
fn identity_comes_from_the_host_registry() {
    let feeder = host("fixture-writer", GRANT);
    feeder.write(HOSTS, registry("fixture-second", "fixture-second", &[]));
    assert_held(&feeder, &["not_named_host"], "environment names the host");
    fs::remove_file(feeder.at(HOSTS)).unwrap();
    assert_held(&feeder, &["not_named_host"], "no registry");
    feeder.write(HOSTS, "invalid JSON");
    assert_held(&feeder, &["not_named_host"], "unreadable registry");
    let feeder = host("fixture-second", GRANT);
    feeder.write(HOSTS, registry("fixture-writer", "fixture-writer", &[]));
    assert_held(&feeder, &["not_named_host"], "environment names another");
}

#[test]
fn the_switch_holds_the_named_host_and_leaves_dry_ticks_alone() {
    let feeder = host("fixture-writer", GRANT);
    feeder.write(MARKER, "");
    assert_held(&feeder, &["switch_present"], "switch");
    let (code, row) = tick(&feeder, &["--dry-run"]);
    assert_eq!(code, 0, "{row}");
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert!(row["live_decision"].is_null(), "{row}");
    assert!(row["failed_conditions"].is_null(), "{row}");
    feeder.write(SITE, "");
    assert_held(&feeder, &["no_setting", "switch_present"], "both");
}

#[test]
fn an_absent_or_malformed_setting_stays_dry() {
    let decision = |value: &str| GRANT.replace("\"D-1234\"", value);
    let named = |value: &str| GRANT.replace("\"fixture-writer\"", value);
    let cases = [
        String::new(),
        "[feeder]\nlive_host = \"fixture-writer\"\n".into(),
        "[feeder]\nlive_decision = \"D-1234\"\n".into(),
        named("\"\""),
        named("[\"fixture-writer\"]"),
        named("\"*\""),
        named("\"fixture-*\""),
        named("\"fixture-writer,fixture-second\""),
        decision("\"\""),
        decision("\"D-12\""),
        decision("\"D-12345\""),
        decision("\"1234\""),
        decision("\"D-abcd\""),
        decision("[\"D-1234\"]"),
        format!("{GRANT}[feeder"),
    ];
    let feeder = host("fixture-writer", "");
    for site in &cases {
        feeder.write(SITE, site);
        assert_held(&feeder, &["no_setting"], site);
    }
    fs::remove_file(feeder.at(SITE)).unwrap();
    assert_held(&feeder, &["no_setting"], "absent file");
    fs::create_dir(feeder.at(SITE)).unwrap();
    assert_held(&feeder, &["no_setting"], "unreadable file");
}

#[test]
fn the_role_check_uses_the_registry_entry_the_grant_resolved() {
    let feeder = host("fixture-writer", GRANT);
    let mut fleet: Value = serde_json::from_str(&registry(
        "fixture-writer",
        "fixture-writer",
        &["fixture-second."],
    ))
    .unwrap();
    fleet["hosts"][1]["roles"] = json!(["orchestrate"]);
    feeder.write(HOSTS, fleet.to_string());
    let out = feeder
        .feed_command()
        .args(FIXED_FACTS)
        .env("FIXTURE_RECEIPT", QUEUED)
        .env("PLANGRAPH_HOST_NAME", "fixture-second.")
        .output()
        .unwrap();
    let row = tick_row(&out);
    assert_eq!(row["decision"], "pending", "{row}");
    assert_eq!(row["host"], "fixture-writer", "{row}");
    assert_eq!(row["live_decision"], "D-1234", "{row}");
}

/// Serve `old` to the first open of `path` and `new` to every later one, replacing the file
/// atomically while the reader holds it, as a concurrent writer would.
fn replace_after_first_read(path: PathBuf, old: String, new: String) {
    let fifo = |path: &Path| {
        let name = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `name` is a NUL-terminated path that outlives the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    };
    fifo(&path);
    std::thread::spawn(move || {
        let mut version = old;
        // Opening blocks until the reader arrives; the fixture's removal ends the loop.
        while let Ok(mut writer) = fs::OpenOptions::new().write(true).open(&path) {
            let next = path.with_extension("next");
            fifo(&next);
            fs::rename(&next, &path).unwrap();
            writer.write_all(version.as_bytes()).unwrap();
            version.clone_from(&new);
        }
    });
}

#[test]
fn one_read_of_the_site_file_serves_the_grant_and_the_registry_path() {
    let feeder = host("fixture-writer", "");
    feeder.write(
        "other.json",
        registry("fixture-second", "fixture-second", &[]),
    );
    // Alone, the old file points at another host's registry and the new one grants nothing.
    let old = format!("{GRANT}[paths]\nhosts = \"~/other.json\"\n");
    fs::remove_file(feeder.at(SITE)).unwrap();
    replace_after_first_read(feeder.at(SITE), old, String::new());
    assert_held(&feeder, &["not_named_host"], "replaced between reads");
}
