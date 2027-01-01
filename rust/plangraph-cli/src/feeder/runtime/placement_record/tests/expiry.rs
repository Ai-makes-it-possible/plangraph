use super::*;
use crate::feeder::runtime::{self, backlog, Transport};
use std::fs;

const START: i64 = 1_600;
const CHECKED: u32 = 250_000_000;

/// Put whole and fractional seconds on the synthetic wall clock.
fn set_time(seconds: i64, nanos: u32) {
    CLOCK.set(Some(DateTime::from_timestamp(seconds, nanos).unwrap()));
}

/// Write a local registry and, when supplied, a collector-shaped authoritative snapshot.
fn fixture(names: &[&str], readings: &[Value]) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let hosts: Vec<_> = names
        .iter()
        .map(|name| {
            json!({"id":name,"aliases":[],"transport":"local","os":"linux","roles":["implement"],
                "state_dir":home.path(),"caps":{"max_runs":4,"max_writers":4,"max_seats":0,
                "max_sessions":1,"mem_floor_mb":1024},"warmup":{"warmup_s":1,"ramp_mb":{}},
                "session_mb":1,"repos":{}})
        })
        .collect();
    write(
        home.path(),
        ".config/plangraph/hosts.json",
        json!({"version":1,"self":names[0],"hosts":hosts}),
    );
    if !readings.is_empty() {
        write(
            home.path(),
            ".local/state/plangraph/placement-shadow/implement.json",
            json!({"now":START-1,"class":"writer","demand":{"mem_mb":4096,"cores":1.0},
                "hosts":readings}),
        );
    }
    home
}

/// Save only synthetic fixture evidence.
fn write(home: &Path, relative: &str, value: Value) {
    let path = home.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, value.to_string()).unwrap();
}

/// Give the two hosts recent CPU samples and distinct readiness-backed disk values.
fn hosts() -> [Value; 2] {
    let mut fern = host("fern", 0.5, 32_768);
    fern["ts"] = json!(START - 1);
    fern["capabilities"]["checked_at_subsec_nanos"] = json!(CHECKED);
    fern["state_disk_free_bytes"] = json!(77_u64 << 30);
    let mut spruce = host("spruce", 2.0, 16_384);
    spruce["ts"] = json!(START - 2);
    spruce["capabilities"]["checked_at"] = json!(START - 4);
    spruce["cargo_free_bytes"] = json!(142_u64 << 30);
    spruce["state_disk_free_bytes"] = json!(66_u64 << 30);
    [fern, spruce]
}

/// Follow the real feeder read through the shared chooser and its headroom receipt.
fn read_at(home: &Path, seconds: i64, nanos: u32) -> Value {
    set_time(seconds, nanos);
    read(home, &Env::new(), seconds, None, &Policy::default())
}

/// Keep the fallback's independent readiness file away from an authoritative candidate.
fn write_fallback(home: &Path, name: &str, at: DateTime<Utc>, ok: Option<Value>, free_gib: u64) {
    let mut row = json!({"host":name,"checked_at":at.to_rfc3339(),"mem_available_mb":2000,
        "cargo_build":{"free_bytes":free_gib<<30}});
    if let Some(ok) = ok {
        row["ok"] = ok;
    }
    write(
        home,
        &format!(".local/state/plangraph/host-ready/{name}.json"),
        row,
    );
}

/// A current measurement backs disk headroom through exactly 600 seconds of readiness.
#[test]
fn fractional_readiness_expires_before_ranking_and_headroom() {
    let home = fixture(&["fern", "spruce"], &hosts());
    let exact = read_at(home.path(), START, CHECKED);
    assert_eq!(exact["winner"], "fern", "{exact}");
    assert_eq!(
        exact["candidates"]["fern"]["build_free_bytes"],
        190_u64 << 30
    );
    assert_eq!(
        exact["candidates"]["fern"]["state_disk_free_bytes"],
        77_u64 << 30
    );
    assert_eq!(exact["candidates"]["spruce"]["rank"], 2, "{exact}");
    write_fallback(
        home.path(),
        "fern",
        DateTime::from_timestamp(START - 1, 0).unwrap(),
        Some(json!(true)),
        55,
    );
    let expired = read_at(home.path(), START, CHECKED + 1);
    assert_eq!(expired["winner"], "spruce", "{expired}");
    let row = &expired["candidates"]["fern"];
    assert!(row["rank"].is_null(), "{expired}");
    assert!(row["build_free_bytes"].is_null(), "{expired}");
    assert!(row["state_disk_free_bytes"].is_null(), "{expired}");
    assert_eq!(row["load_per_core"], 0.5 / 8.0, "{expired}");
    assert_eq!(row["free_memory_mb"], 32_768, "{expired}");
    assert_eq!(
        expired["candidates"]["spruce"]["build_free_bytes"],
        142_u64 << 30
    );
    assert_eq!(
        expired["candidates"]["spruce"]["state_disk_free_bytes"],
        66_u64 << 30
    );
}

/// Malformed and future fractions refuse their own candidate while its peer can win.
#[test]
fn invalid_or_future_readiness_leaves_the_other_host_placeable() {
    for fraction in [
        Value::Null,
        json!(-1),
        json!("1"),
        json!(0.5),
        json!(1_000_000_000),
        json!(CHECKED + 1),
    ] {
        let [mut fern, spruce] = hosts();
        fern["capabilities"]["checked_at"] = json!(START);
        fern["capabilities"]["checked_at_subsec_nanos"] = fraction.clone();
        let home = fixture(&["fern", "spruce"], &[fern, spruce]);
        let record = read_at(home.path(), START, CHECKED);
        assert_eq!(record["winner"], "spruce", "{fraction}: {record}");
        let row = &record["candidates"]["fern"];
        let expected = if fraction == json!(CHECKED + 1) {
            "unknown: future readiness"
        } else {
            "invalid host-ready checked_at"
        };
        assert_eq!(row["refusal"], expected, "{fraction}: {record}");
        assert!(row["build_free_bytes"].is_null(), "{record}");
        assert!(row["state_disk_free_bytes"].is_null(), "{record}");
    }
}

/// Fallback needs a fresh affirmative verdict before it can expose build capacity.
#[test]
fn fallback_build_headroom_requires_affirmative_precise_readiness() {
    let home = fixture(&["fern", "spruce"], &[]);
    let boundary = DateTime::from_timestamp(START - 600, CHECKED).unwrap();
    write_fallback(home.path(), "spruce", boundary, Some(json!(true)), 48);
    for ok in [Some(json!(false)), None, Some(json!("true"))] {
        write_fallback(home.path(), "fern", boundary, ok, 55);
        let record = read_at(home.path(), START, CHECKED);
        assert_eq!(record["evaluated"], false, "{record}");
        assert!(record["winner"].is_null(), "{record}");
        assert!(
            record["candidates"]["fern"]["build_free_bytes"].is_null(),
            "{record}"
        );
        assert_eq!(
            record["candidates"]["spruce"]["build_free_bytes"],
            48_u64 << 30
        );
    }
    write_fallback(home.path(), "fern", boundary, Some(json!(true)), 55);
    let exact = read_at(home.path(), START, CHECKED);
    assert_eq!(
        exact["candidates"]["fern"]["build_free_bytes"],
        55_u64 << 30
    );
    write_fallback(
        home.path(),
        "fern",
        DateTime::from_timestamp(START, CHECKED + 2).unwrap(),
        Some(json!(true)),
        55,
    );
    let record = read_at(home.path(), START, CHECKED + 1);
    for name in ["fern", "spruce"] {
        assert!(
            record["candidates"][name]["build_free_bytes"].is_null(),
            "{record}"
        );
    }
}

struct KeeperRead {
    expires_during_keeper: bool,
}

impl Transport for KeeperRead {
    /// Advance the clock while the real tick fetches admission inputs.
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        assert!(body.is_none());
        match verb {
            "attempts?fmt=json&since=7d" => Ok(json!([])),
            "feeder_backoff?fmt=json&project=plangraph" => {
                if self.expires_during_keeper {
                    set_time(START, CHECKED + 1);
                }
                Ok(json!({"items":{},"limits":{}}))
            }
            _ => panic!("unexpected Keeper request {verb}"),
        }
    }
}

/// Evidence may age out while a tick is still reading Keeper or the landing backlog.
#[test]
fn feeder_tick_places_after_keeper_and_backlog() {
    let home = fixture(&["fern", "spruce"], &hosts());
    let state = home.path().join(".local/state/plangraph");
    write(
        home.path(),
        ".config/plangraph/feeder-facts.json",
        json!({"host":"fern","observed_at":START,"now":START,"free_ram_bytes":32_u64<<30,
            "free_disk_bytes":190_u64<<30,"quota_remaining_percent":90.0,"running_writers":0,
            "kill_switch":false}),
    );
    let mut options =
        runtime::options(home.path(), &["--once".into(), "--dry-run".into()]).unwrap();
    options.repo = home.path().into();
    options.clock = || START;
    options.local_quota = |_, _| Ok(json!([]));
    let policy = Policy {
        landing_backlog_max: Some(5),
        ..Policy::default()
    };
    for expires_during_keeper in [true, false] {
        set_time(START, CHECKED);
        options.landing_backlog = if expires_during_keeper {
            |_, _, max| {
                assert_eq!(CLOCK.get().unwrap().timestamp_subsec_nanos(), CHECKED + 1);
                backlog::project(max.unwrap(), Ok(0))
            }
        } else {
            |_, _, max| {
                assert_eq!(CLOCK.get().unwrap().timestamp_subsec_nanos(), CHECKED);
                set_time(START, CHECKED + 1);
                backlog::project(max.unwrap(), Ok(0))
            }
        };
        let row = runtime::decide(
            home.path(),
            &Env::new(),
            &options,
            &state,
            policy.clone(),
            Some("fern"),
            false,
            false,
            &json!({"items":[]}),
            &[],
            None,
            Some(&KeeperRead {
                expires_during_keeper,
            }),
        )
        .unwrap();
        assert_eq!(row["placement"]["winner"], "spruce", "{row}");
        assert!(
            row["placement"]["candidates"]["fern"]["build_free_bytes"].is_null(),
            "{row}"
        );
        assert!(
            row["refusals"]
                .as_array()
                .unwrap()
                .iter()
                .any(|why| why == "another_host_ranked_first"),
            "{row}"
        );
    }
}
