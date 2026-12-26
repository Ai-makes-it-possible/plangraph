use super::*;

fn reading(host: &str, free: u64, name: &str) -> Reading {
    Reading {
        host: host.to_owned(),
        mem_total_mb: 100,
        mem_available_mb: free,
        swap_total_mb: 20,
        swap_free_mb: 1,
        top_rss: vec![Rss {
            pid: 1,
            name: name.to_owned(),
            rss_mb: 30,
        }],
        killed: None,
    }
}

#[test]
fn memory_split_names_the_loaded_and_spare_hosts_and_top_processes() {
    let low = reading("busy", 24, "fixture-compiler");
    assert!(signals(&[
        reading("busy", 25, "fixture-compiler"),
        reading("spare", 76, "fixture-runner")
    ])
    .is_empty());
    assert!(signals(&[low.clone(), reading("spare", 75, "fixture-runner")]).is_empty());
    let findings = signals(&[low, reading("spare", 76, "fixture-runner")]);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].subject, "busy");
    assert!(findings[0].summary.contains("fixture-compiler"));
    assert_eq!(findings[0].evidence["spare"]["host"], "spare");
    assert_eq!(findings[0].evidence["constrained"]["swap_free_mb"], 1);
}

/// Oversight refuses stale observations and replacements even when the PID is the same.
#[cfg(target_os = "linux")]
#[test]
fn spawnd_rss_oversight_ignores_stale_or_replaced_instances() {
    use pg_worker_core::run::spawnd_rss::{Instance, DEFAULT_CAP_BYTES, SAMPLE_MAX_AGE_SECS};
    let state = tempfile::tempdir().unwrap();
    let proc_root = std::path::Path::new("/proc");
    let mut sample = Sample {
        instance: Instance::read(proc_root, std::process::id()),
        source: Some("proc_status_vmrss".into()),
        rss_bytes: Some(DEFAULT_CAP_BYTES + 1),
        cap_bytes: DEFAULT_CAP_BYTES,
        restart_enabled: false,
        observed_at: 100,
        serve_elapsed_seconds: 30,
        action: "restart_disabled".into(),
    };
    let path = state.path().join(SAMPLE_FILE);
    std::fs::write(&path, serde_json::to_vec(&sample).unwrap()).unwrap();
    assert!(rss_sample(state.path(), proc_root, 100).unwrap().over_cap());
    assert!(rss_sample(state.path(), proc_root, 101 + SAMPLE_MAX_AGE_SECS).is_none());
    sample.instance.as_mut().unwrap().start_ticks += 1;
    std::fs::write(path, serde_json::to_vec(&sample).unwrap()).unwrap();
    assert!(rss_sample(state.path(), proc_root, 100).is_none());
}

/// The registry may name this computer by an alias; it is still read without a route.
#[test]
fn an_alias_that_names_this_computer_is_read_directly() {
    let registry = json!({"version": 1, "self": "Here", "hosts": [{
        "id": "box-a", "aliases": ["here"], "transport": "ssh", "env": {}, "os": "linux",
        "state_dir": "/tmp/state",
        "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1,
                 "mem_floor_mb": 1024},
        "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1024,
        "roles": ["implement"], "repos": {}}]});
    let registry = HostRegistry::from_json_str(&registry.to_string()).unwrap();
    assert_eq!(route(&registry, "box-a"), Ok(Vec::new()));
}
