use super::*;
use crate::hosts::HostClass;
use serde_json::{json, Value};

pub(super) fn reading(host: &str, total_gib: u64, free_gib: u64, cpus: usize, load: f64) -> Value {
    json!({
        "host":host, "ts":1000, "reachable":true, "placement_open":true,
        "mem_total_mb":total_gib * 1024, "mem_available_mb":free_gib * 1024, "mem_floor_mb":2048,
        "cpus":cpus, "load1":load, "load5":load,
        "swap_used_mb":8192, "swap_in_pages_per_s":0.0, "psi_mem_avg10":0.0, "psi_cpu_avg10":0.0,
        "work_free_bytes":80000000000_u64, "cargo_free_bytes":80000000000_u64,
        "capabilities":{
            "checked_at":1000, "sandbox_ok":true, "tools_ok":true, "tokens_ok":true,
            "trust_ok":true, "cargo_tools_ok":true, "keeper_ok":true,
            "run_root_ok":true, "target_dir_ok":true
        }
    })
}

/// A current probe can carry the previous sweep through another publication cycle.
#[test]
fn host_ready_age_is_independent_of_load_age() {
    let mut host = reading("fixture", 32, 24, 8, 0.0);
    host["ts"] = json!(1480);
    let mut request: Request = serde_json::from_value(json!({
        "now":1600, "class":"writer", "demand":{"mem_mb":1024,"cores":1.0},
        "hosts":[host]
    }))
    .unwrap();
    assert_eq!(decide(&request).unwrap().host.as_deref(), Some("fixture"));
    request.hosts[0].ts += 1;
    request.now += 1;
    assert_eq!(
        decide(&request).unwrap().refusals[0].reason,
        "unknown: readiness 601 s old"
    );
    request.hosts[0].ts -= 1;
    assert_eq!(
        decide(&request).unwrap().refusals[0].reason,
        "unknown: reading 121 s old"
    );
}

#[test]
fn unwritable_target_excludes_builds_and_unwritable_run_root_excludes_all_runs() {
    let host = reading("fixture", 32, 24, 8, 0.0);
    let mut request: Request = serde_json::from_value(json!({
        "now":1000, "class":"cargo_test", "demand":{"mem_mb":1024,"cores":1.0},
        "hosts":[host]
    }))
    .unwrap();
    assert_eq!(decide(&request).unwrap().host.as_deref(), Some("fixture"));
    request.hosts[0]
        .capabilities
        .as_mut()
        .unwrap()
        .target_dir_ok = Some(false);
    assert!(decide(&request).unwrap().host.is_none());
    request.class = RunClass::Reviewer;
    assert_eq!(decide(&request).unwrap().host.as_deref(), Some("fixture"));
    request.hosts[0].capabilities.as_mut().unwrap().run_root_ok = Some(false);
    assert!(decide(&request).unwrap().host.is_none());
}

#[test]
fn recorded_headroom_replay() {
    let mut ctl = reading("ctl", 16, 4, 6, 3.0);
    ctl["controller"] = json!(true);
    let build = reading("build", 30, 20, 12, 2.0);
    let work = reading("work", 64, 60, 32, 4.0);
    let mut request: Request = serde_json::from_value(json!({
        "now":1000, "class":"reviewer", "demand":{"mem_mb":1024,"cores":1.0},
        "hosts":[ctl, build, work]
    }))
    .unwrap();
    assert_eq!(decide(&request).unwrap().host.as_deref(), Some("work"));
    request.hosts[2].load1 = Some(23.8);
    assert_eq!(decide(&request).unwrap().host.as_deref(), Some("work"));
    request.class = RunClass::CargoTest;
    request.demand = Demand {
        mem_mb: 8192,
        cores: 4.0,
    };
    assert_eq!(decide(&request).unwrap().host.as_deref(), Some("build"));
    request.hosts[1].cargo_slots_free = Some(0);
    assert!(decide(&request).unwrap().host.is_none());
    request.class = RunClass::Reviewer;
    request.demand = Demand {
        mem_mb: 1024,
        cores: 1.0,
    };
    request.hosts[2].cargo_slots_free = Some(0);
    assert_eq!(decide(&request).unwrap().host.as_deref(), Some("work"));
    request.hosts[2].swap_in_pages_per_s = Some(201.0);
    assert_eq!(decide(&request).unwrap().host.as_deref(), Some("build"));
    request.now = 1121;
    request.hosts[0].ts = 1121;
    request.hosts[0].capabilities.as_mut().unwrap().checked_at = 1121;
    assert!(decide(&request).unwrap().host.is_none());
    request.class = RunClass::SessionAttended;
    assert_eq!(decide(&request).unwrap().host.as_deref(), Some("ctl"));
}

#[cfg(target_os = "linux")]
#[test]
fn probe_reads_pressure_and_swap_from_fixture_proc_root() {
    let proc = tempfile::tempdir().unwrap();
    let root = proc.path();
    std::fs::create_dir(root.join("pressure")).unwrap();
    std::fs::write(
        root.join("meminfo"),
        "MemTotal: 8192000 kB\nMemAvailable: 4096000 kB\nSwapTotal: 1024 kB\nSwapFree: 0 kB\n",
    )
    .unwrap();
    std::fs::write(root.join("loadavg"), "0.80 0.86 0.90 1/10 2").unwrap();
    std::fs::write(
        root.join("pressure/cpu"),
        "some avg10=21.00 avg60=9.00 avg300=1.01 total=5",
    )
    .unwrap();
    std::fs::write(
        root.join("pressure/memory"),
        "some avg10=3.25 avg60=2.00 avg300=1.00 total=5",
    )
    .unwrap();
    std::fs::write(
        root.join("pressure/io"),
        "some avg10=63.00 avg60=50.00 avg300=20.00 total=5",
    )
    .unwrap();
    std::fs::write(root.join("vmstat"), "pswpout 99\npswpin 71\n").unwrap();
    let observed = crate::host_probe::probe_load_optional_at("build", root, 8, 5000).unwrap();
    assert_eq!(observed.psi_cpu_avg10, Some(21.0));
    assert_eq!(observed.psi_mem_avg10, Some(3.25));
    assert_eq!(observed.psi_io_avg10, Some(63.0));
    assert_eq!(observed.pressure_error, None);
    assert_eq!(observed.swap_in_pages, Some(71));
    std::fs::write(root.join("pressure/io"), "malformed").unwrap();
    let bad = crate::host_probe::probe_load_optional_at("build", root, 8, 5000).unwrap();
    assert_eq!(
        bad.pressure_error.as_deref(),
        Some("unknown: malformed I/O pressure")
    );
    std::fs::write(root.join("vmstat"), "pswpin invalid\n").unwrap();
    assert_eq!(
        crate::host_probe::probe_load_optional_at("build", root, 8, 5000)
            .unwrap()
            .swap_in_pages,
        None,
    );
}

#[test]
fn learn_prefers_sampled_p90_with_minimum_and_clamps() {
    let seed = Demand {
        mem_mb: 1024,
        cores: 2.0,
    };
    let class = RunClass::Writer;
    let host = HostClass::Worker;
    let runs: Vec<_> = (1..=10)
        .map(|ended_at| learn::CompletedRun {
            class,
            host_class: host,
            ended_at,
            peak_rss_mb: ended_at * 512,
            cpu_seconds: 1.0,
            wall_s: 10.0,
        })
        .collect();
    assert_eq!(
        learn::demand(seed, &runs[..9], class, host, 10).mem_mb,
        1024
    );
    let learned = learn::demand(seed, &runs, class, host, 10);
    assert_eq!(learned.mem_mb, 2048);
    assert_eq!(learned.cores, 1.0);
}

#[test]
fn cpu_watermarks_hold_over_flapping_samples() {
    let marks = Watermarks::default();
    let mut closed = false;
    for (load, expected) in [
        (0.91, false),
        (0.93, true),
        (0.91, true),
        (0.85, true),
        (0.84, false),
    ] {
        closed = marks.closed(closed, load);
        assert_eq!(closed, expected, "load {load}");
    }
}

#[test]
fn committed_reservations_reduce_capacity_until_expiry() {
    let state = tempfile::tempdir().unwrap();
    let host = reading("build", 30, 20, 12, 2.0);
    let request = |now| {
        let mut host = host.clone();
        host["ts"] = json!(now);
        host["capabilities"]["checked_at"] = json!(now);
        serde_json::from_value(json!({
            "now":now, "class":"writer", "demand":{"mem_mb":10240,"cores":1.0}, "hosts":[host]
        }))
        .unwrap()
    };
    let first = ledger::reserve(state.path(), "run-first", request(1000), || Ok(1000)).unwrap();
    assert_eq!(first.host.as_deref(), Some("build"));
    let blocked = ledger::reserve(state.path(), "run-second", request(1001), || Ok(1001)).unwrap();
    assert!(blocked.host.is_none());
    let next = ledger::reserve(state.path(), "run-second", request(1120), || Ok(1120)).unwrap();
    assert_eq!(next.host.as_deref(), Some("build"));
    ledger::release(state.path(), "run-second").unwrap();
    let retry = ledger::reserve(state.path(), "run-retry", request(1121), || Ok(1121)).unwrap();
    assert_eq!(retry.host.as_deref(), Some("build"));
}

/// Load-only hosts prefer available CPU even when memory is identical.
#[test]
fn placement_prefers_lower_load_at_equal_ram() {
    for class in ["writer", "reviewer", "session_attended"] {
        let request: Request = serde_json::from_value(json!({
            "now":1000, "class":class, "demand":{"mem_mb":1024,"cores":1.0},
            "hosts":[reading("busy", 32, 24, 10, 6.0), reading("free", 32, 24, 10, 3.0)]
        }))
        .unwrap();
        assert_eq!(
            decide(&request).unwrap().ranking,
            ["free", "busy"],
            "{class}"
        );
    }
}

/// High I/O pressure closes a disk even when CPU load and pressure leave room.
#[test]
fn pressure_separates_io_wait_from_cpu_contention() {
    let mut host = reading("fixture", 32, 24, 12, 2.0);
    host["psi_cpu_avg10"] = json!(0.5);
    host["psi_io_avg10"] = json!(63.0);
    host["work_drive"] = json!("/fixture/work");
    let mut request: Request = serde_json::from_value(json!({
        "now":1000, "class":"writer", "demand":{"mem_mb":1024,"cores":1.0},
        "hosts":[host]
    }))
    .unwrap();
    let busy = decide(&request).unwrap();
    assert!(busy.refusals[0].reason.contains("disk busy"), "{busy:?}");
    request.hosts[0] = serde_json::from_value({
        host["psi_io_avg10"] = json!(1.0);
        host
    })
    .unwrap();
    assert_eq!(decide(&request).unwrap().host.as_deref(), Some("fixture"));
}

/// Each selected volume must meet its own floor even when the other has ample capacity.
#[test]
fn writer_checks_work_and_cargo_volumes_separately() {
    let mut host = reading("fixture", 32, 24, 12, 0.0);
    host["work_drive"] = json!("/fixture/work");
    host["cargo_drive"] = json!("/fixture/build");
    for (low, other, drive) in [
        ("work_free_bytes", "cargo_free_bytes", "/fixture/work"),
        ("cargo_free_bytes", "work_free_bytes", "/fixture/build"),
    ] {
        host[low] = json!(1 << 30);
        host[other] = json!(700_u64 << 30);
        let request: Request = serde_json::from_value(json!({
            "now":1000, "class":"writer", "demand":{"mem_mb":1024,"cores":1.0},
            "hosts":[host]
        }))
        .unwrap();
        let choice = decide(&request).unwrap();
        assert!(choice.host.is_none(), "{choice:?}");
        assert!(choice.refusals[0].reason.contains(drive), "{choice:?}");
    }
}

/// Reading freshness and capability freshness have independent cutoffs.
#[test]
fn reading_and_readiness_ages_are_checked_independently() {
    let mut host = reading("fixture", 32, 24, 12, 0.0);
    host["live"] = json!(true);
    host["release"] = json!({
        "launch_protocol":1,"run_record_schema":1,"placement_record_schema":1,
        "activation":"active","installed_at":1000,"behind_main":0
    });
    let mut request: Request = serde_json::from_value(json!({
        "now":1300,"class":"reviewer","demand":{"mem_mb":1024,"cores":1},
        "hosts":[host]
    }))
    .unwrap();
    request.hosts[0].ts = 1180;
    assert_eq!(decide(&request).unwrap().host.as_deref(), Some("fixture"));
    request.hosts[0].ts = 1179;
    assert_eq!(
        decide(&request).unwrap().refusals[0].reason,
        "unknown: reading 121 s old"
    );
    request.hosts[0].ts = 1300;
    request.now = 1301;
    assert_eq!(
        decide(&request).unwrap().refusals[0].reason,
        "unknown: readiness 301 s old"
    );
}

/// Only compatible, fully activated releases stay eligible while main advances.
#[test]
fn placement_uses_release_contract_instead_of_commit_equality() {
    let mut behind = reading("behind", 32, 24, 8, 0.0);
    behind["ts"] = json!(100_000);
    behind["capabilities"]["checked_at"] = json!(100_000);
    behind["release"] = json!({
        "launch_protocol":1, "run_record_schema":1, "placement_record_schema":1,
        "activation":"active", "installed_at":99_000, "behind_main":16
    });
    let mut request: Request = serde_json::from_value(json!({
        "now":100_000, "class":"writer", "demand":{"mem_mb":1024,"cores":1.0},
        "hosts":[behind]
    }))
    .unwrap();
    let choice = decide(&request).unwrap();
    assert_eq!(choice.host.as_deref(), Some("behind"));
    assert!(choice.observations["behind"].contains("behind by 16"));
    assert!(choice.inputs["behind"].contains("behind_main=16"));

    let first_refused = super::release::MAX_COMMITS_BEHIND_MAIN + 1;
    for checkout_lag in [false, true] {
        let mut old = behind.clone();
        if checkout_lag {
            old["capabilities"]["checkout_behind_main"] = json!(first_refused);
        } else {
            old["release"]["behind_main"] = json!(first_refused);
        }
        request.hosts[0] = serde_json::from_value(old).unwrap();
        let choice = decide(&request).unwrap();
        assert!(choice.host.is_none());
        assert!(choice.refusals[0]
            .reason
            .contains(&format!("behind main by {first_refused} commits")));
    }
    request.hosts[0] = serde_json::from_value(behind.clone()).unwrap();

    let mut current = behind.clone();
    current["host"] = json!("current");
    current["release"]["behind_main"] = json!(0);
    request.hosts.push(serde_json::from_value(current).unwrap());
    request.last_host = Some("behind".into());
    assert_eq!(decide(&request).unwrap().ranking, ["current", "behind"]);

    for (field, value, reason) in [
        ("launch_protocol", json!(2), "launch protocol mismatch"),
        ("run_record_schema", json!(2), "run record schema mismatch"),
        (
            "placement_record_schema",
            json!(2),
            "placement record schema mismatch",
        ),
        ("activation", json!("failed"), "failed activation"),
        ("activation", json!("partial"), "half activation"),
        ("installed_at", json!(13_599), "install older than 24 hours"),
    ] {
        let mut rejected = behind.clone();
        rejected["release"][field] = value;
        request.hosts[0] = serde_json::from_value(rejected).unwrap();
        let choice = decide(&request).unwrap();
        assert_eq!(choice.host.as_deref(), Some("current"));
        assert!(
            choice.refusals[0].reason.contains(reason),
            "{field}: {choice:?}"
        );
    }
}

/// The live and minute publishers retain independent requests across the transition to stale data.
#[test]
fn writer_shadow_uses_live_then_minute_without_overwriting_either() {
    let state = tempfile::tempdir().unwrap();
    let registry = || {
        crate::hosts::HostRegistry::from_json_str(&json!({
        "version":1,"self":"live","hosts": (["live","minute"].map(|id| json!({
            "id":id,"aliases":[],"os":"linux","transport":"local","roles":["implement"],
            "state_dir":state.path(),"repos":{},"session_mb":1024,
            "warmup":{"warmup_s":1,"ramp_mb":{"implement":1024}},
            "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024}
        })))
    }).to_string()).map_err(|error| error.to_string())
    };
    let request: Request = serde_json::from_value(json!({
        "now":1000,"class":"writer","demand":{"mem_mb":1024,"cores":1.0},
        "hosts":[reading("live",32,24,8,0.0)]
    }))
    .unwrap();
    let mut minute: HostReading =
        serde_json::from_value(reading("minute", 32, 24, 8, 0.0)).unwrap();
    minute.ts = 1100;
    shadow::write_live(state.path(), "implement", &request).unwrap();
    shadow::write_writer(state.path(), 1100, request.demand, &[minute]).unwrap();
    let chosen = |now| {
        let request = shadow::read(state.path(), "implement", now, registry)
            .unwrap()
            .unwrap();
        decide(&request).unwrap().host.unwrap()
    };
    assert_eq!(chosen(1120), "live");
    assert_eq!(chosen(1121), "minute");
}
