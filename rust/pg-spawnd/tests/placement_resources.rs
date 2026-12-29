#![cfg(unix)]

#[path = "common/binary.rs"]
mod binary;

use pg_worker_core::{
    fleet_collect::{self, Observation, Readiness},
    hosts::HostRegistry,
};
use serde_json::{json, Value};
use std::{io, process::Command};

/// One collection through the normal fleet publisher, then a spawner replay of its own receipt.
#[test]
fn placement_receipt_retains_live_order_and_denials_in_both_registry_orders() {
    for reverse in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let now = fleet_collect::now();
        let mut hosts: Vec<_> = ["fixture-origin", "fixture-busy", "fixture-idle", "fixture-full",
            "fixture-stale", "fixture-silent", "fixture-wrong", "fixture-tools"]
            .into_iter().map(|id| json!({
                "id":id,"aliases":[],"os":"linux","transport":if id=="fixture-origin" {"local"} else {"ssh"},
                "roles":["implement"],"state_dir":root.path(),"session_mb":4096,
                "warmup":{"warmup_s":1,"ramp_mb":{"implement":4096}},
                "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
                "repos":{}
            })).collect();
        if reverse {
            hosts.reverse();
        }
        let registry = HostRegistry::from_json_str(
            &json!({
                "version":1,"self":"fixture-origin","hosts":hosts
            })
            .to_string(),
        )
        .unwrap();
        fleet_collect::publish(root.path(), &registry, || now, |host| {
            if host.id == "fixture-silent" {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "probe timed out"));
            }
            let at = if host.id == "fixture-stale" { now - 900 } else { now };
            let id = if host.id == "fixture-wrong" { "fixture-idle" } else { &host.id };
            serde_json::from_value::<Observation>(json!({
                "probe":{"host_id":id,"ts_ms":at*1000,"os":"linux","cpus":8,
                    "mem_total_mb":32000,"mem_available_mb":24000,
                    "load1":match id { "fixture-idle" => 1.0, "fixture-busy" => 3.0, "fixture-full" => 9.0, _ => 2.0 },
                    "swap_total_mb":0,"swap_free_mb":0,"psi_cpu_avg10":1.0,"psi_mem_avg10":0.0},
                "placement":{"Ok":{"work":["/fixture/work",30_u64<<30],"build":["/fixture/ssd",30_u64<<30],
                    "ramp_mb":4096,"load_limit":0.85,"pressure_limit":20.0,"cpu_avg60":1.0,"io":2.0}},
                "runs":0,"ready":0,"running_writers":0,"swap_in_pages_per_s":0.0,
                "sessions":[],"top_rss":[]
            })).map_err(io::Error::other)
        }, |host| Ok(Readiness {
            capabilities: serde_json::from_value(json!({
                "checked_at":now,"sandbox_ok":true,"tools_ok":host.id != "fixture-tools",
                "tokens_ok":true,"trust_ok":true,"keeper_ok":true,"run_root_ok":true,
                "target_dir_ok":true,"python_ok":true
            })).unwrap(),
            work_free_bytes:None, cargo_free_bytes:None,
        })).unwrap();
        let file = root.path().join("placement-shadow/implement.json");
        let output = Command::new(binary::spawnd())
            .env_clear()
            .args(["place", "--json", "--readings"])
            .arg(file)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let choice: Value = serde_json::from_slice(&output.stdout).unwrap();
        let rank = |id| {
            choice["ranking"]
                .as_array()
                .unwrap()
                .iter()
                .position(|host| host == id)
                .unwrap()
        };
        assert!(rank("fixture-idle") < rank("fixture-busy"), "{choice}");
        for (host, expected) in [
            ("fixture-full", "CPU"),
            ("fixture-stale", "old"),
            ("fixture-silent", "timed out"),
            ("fixture-wrong", "identity mismatch"),
            ("fixture-tools", "tools"),
        ] {
            let row = choice["refusals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["host"] == host)
                .unwrap();
            assert!(row["reason"].as_str().unwrap().contains(expected), "{row}");
        }
        assert!(choice["inputs"]["fixture-idle"]
            .as_str()
            .unwrap()
            .contains("psi_io_avg10=2"));
    }
}
