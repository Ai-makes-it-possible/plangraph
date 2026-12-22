//! The public command launches only on the one host the owner's site setting names.
use super::feeder_safety_support::{tick_row, Feeder, FIXED_FACTS, JOURNAL, MARKER};
use super::pipe::{assert_never_opened, mkfifo};
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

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
/// while the reader holds it, as a concurrent writer would.
fn replace_after_first_read(path: PathBuf, old: String, new: String) -> JoinHandle<()> {
    mkfifo(&path);
    std::thread::spawn(move || {
        // Opening blocks until the reader arrives.
        let mut writer = fs::OpenOptions::new().write(true).open(&path).unwrap();
        let next = path.with_extension("next");
        fs::write(&next, new).unwrap();
        fs::rename(&next, &path).unwrap();
        writer.write_all(old.as_bytes()).unwrap();
    })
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
    let writer = replace_after_first_read(feeder.at(SITE), old, String::new());
    assert_held(&feeder, &["not_named_host"], "replaced between reads");
    writer.join().unwrap();
}

/// A pipe at `path` with a writer that stays blocked until something opens it for reading.
fn waiting_writer(path: PathBuf, text: String) -> JoinHandle<()> {
    mkfifo(&path);
    std::thread::spawn(move || {
        let mut writer = fs::OpenOptions::new().write(true).open(path).unwrap();
        // A reader that only inspects the file type may be gone already.
        let _ = writer.write_all(text.as_bytes());
    })
}

/// Let a writer that is still waiting return.
fn release(path: &Path, writer: JoinHandle<()>) {
    let reader = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .unwrap();
    writer.join().unwrap();
    drop(reader);
}

#[test]
fn a_live_tick_without_a_grant_opens_no_registry() {
    for site in ["", "[feeder]\nlive_host = \"fixture-writer\"\n"] {
        let feeder = host("fixture-writer", site);
        fs::remove_file(feeder.at(HOSTS)).unwrap();
        assert_never_opened(&feeder.at(HOSTS), || {
            assert_held(&feeder, &["no_setting"], site);
        });
    }
}

#[test]
fn a_registry_that_is_not_a_regular_file_is_not_read() {
    let feeder = host("fixture-writer", "");
    fs::remove_file(feeder.at(HOSTS)).unwrap();
    let text = registry("fixture-writer", "fixture-writer", &[]);
    let writer = waiting_writer(feeder.at(HOSTS), text);
    let (_, row) = tick(&feeder, &["--dry-run"]);
    assert_eq!(row["reason"], "JSON file unreadable", "{row}");
    release(&feeder.at(HOSTS), writer);
}

/// Run one public tick under another configured host name.
fn tick_as(feeder: &Feeder, name: &str, args: &[&str]) -> Value {
    let out = feeder
        .feed_command()
        .args(args)
        .env("FIXTURE_RECEIPT", QUEUED)
        .env("PLANGRAPH_HOST_NAME", name)
        .output()
        .unwrap();
    assert!(!feeder.at("unexpected").exists(), "{out:?}");
    tick_row(&out)
}

#[test]
fn a_dotted_inventory_host_is_not_the_writer_it_resembles() {
    let feeder = host("fixture-writer", GRANT);
    let mut fleet: Value =
        serde_json::from_str(&registry("fixture-writer", "fixture-writer", &[])).unwrap();
    fleet["hosts"].as_array_mut().unwrap().push(json!({
        "id":"fixture-writer.","class":"server","aliases":[],"transport":"local","os":"linux",
        "state_dir":"","caps":{"max_runs":0,"max_writers":0,"max_seats":0,"max_sessions":0,
        "mem_floor_mb":0},"warmup":{"warmup_s":0,"ramp_mb":{}},"session_mb":0,"roles":[],
        "repos":{}
    }));
    fleet["self"] = json!("fixture-writer.");
    feeder.write(HOSTS, fleet.to_string());
    let live = tick_as(&feeder, "fixture-writer.", FIXED_FACTS);
    assert_eq!(
        live["failed_conditions"],
        json!(["not_named_host"]),
        "{live}"
    );
    assert!(!feeder.at("spawns").exists());
    let args = [FIXED_FACTS, &["--dry-run"]].concat();
    let dry = tick_as(&feeder, "fixture-writer.", &args);
    assert_eq!(dry["reason"], "non_writer_host", "{dry}");
    assert_eq!(dry["host"], "fixture-writer.", "{dry}");
}

/// A registry alias of the writer that the feeder policy maps to its own, smaller cap.
fn aliased_by_policy() -> Feeder {
    let feeder = host("fixture-writer", "");
    feeder.write(
        HOSTS,
        registry("fixture-writer", "fixture-writer", &["runner.example"]),
    );
    feeder.write(
        "policy.toml",
        "ram_per_run_bytes = 1\nram_floor_bytes = 0\nwindows_ram_floor_bytes = 0\n\
         disk_floor_bytes = 1\ncpu_pressure_max_percent = 100\n\
         [max_writers]\nfixture-writer = 3\nlimited = 1\n\
         [host_aliases]\n\"runner.example\" = \"limited\"\n",
    );
    feeder
}

#[test]
fn live_admission_uses_the_policy_alias_of_the_configured_name() {
    let feeder = aliased_by_policy();
    let row = tick_as(&feeder, "runner.example", &["--live-facts", "--dry-run"]);
    assert_eq!(row["limits"]["configured_writer_cap"], 1, "{row}");
    assert_eq!(row["host"], "fixture-writer", "{row}");
    // A cap listed under the configured name itself applies to the host it resolves to.
    let policy = fs::read_to_string(feeder.at("policy.toml")).unwrap();
    let policy = policy.split("[host_aliases]").next().unwrap();
    let policy = policy.replace("limited = 1", "\"runner.example\" = 2");
    feeder.write("policy.toml", policy);
    let row = tick_as(&feeder, "runner.example", &["--live-facts", "--dry-run"]);
    assert_eq!(row["limits"]["configured_writer_cap"], 2, "{row}");
    assert_eq!(row["host"], "fixture-writer", "{row}");
}

#[test]
fn the_override_and_the_facts_host_resolve_alike() {
    let feeder = aliased_by_policy();
    let mut facts: Value =
        serde_json::from_slice(&fs::read(feeder.at("facts.json")).unwrap()).unwrap();
    facts["host"] = json!("runner.example");
    feeder.write("facts.json", facts.to_string());
    let args = [FIXED_FACTS, &["--dry-run"]].concat();
    let row = tick_as(&feeder, "runner.example", &args);
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(row["host"], "fixture-writer", "{row}");
}

#[test]
fn a_policy_alias_to_a_cap_name_keeps_the_host_profile_ceiling() {
    let feeder = aliased_by_policy();
    let policy = fs::read_to_string(feeder.at("policy.toml")).unwrap();
    feeder.write("policy.toml", policy.replace("limited = 1", "limited = 5"));
    fs::create_dir_all(feeder.at("configuration/hosts")).unwrap();
    feeder.write(
        "configuration/hosts/fixture-writer.toml",
        "host = 'fixture-writer'\nmax_writers = 1\n",
    );
    let row = tick_as(&feeder, "runner.example", &["--live-facts", "--dry-run"]);
    assert_eq!(row["limits"]["configured_writer_cap"], 5, "{row}");
    // The ceiling comes from the profile alone; load pacing can lower the limit without it.
    assert_eq!(row["capacity"]["writer_ceiling"], 1, "{row}");
    assert_eq!(row["capacity"]["writer_limit"], 1, "{row}");
}
