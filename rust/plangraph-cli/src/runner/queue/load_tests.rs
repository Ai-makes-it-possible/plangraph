use super::*;
use crate::runner::queue::load::{self, LoadReading, Sampling};
use pg_worker_core::host_probe::{HostProbe, DEFAULT_CPU_LOAD_THRESHOLD};
use pg_worker_core::hosts::HostRegistry;

impl PoolWriter for Fake {
    /// Supply the fixture's load reading for the authenticated label.
    fn load_readings(
        &mut self,
        labels: &[&str],
        _: &mut Sampling,
    ) -> Option<BTreeMap<String, LoadReading>> {
        if self.no_host_list {
            return None;
        }
        let readings = labels
            .iter()
            .filter_map(|&label| {
                Some((
                    label.to_owned(),
                    LoadReading::new(self.load1, 1, DEFAULT_CPU_LOAD_THRESHOLD)?,
                ))
            })
            .collect();
        Some(readings)
    }

    /// Write GitHub's label mutation into the fixture inventory for readback.
    fn label(&mut self, id: u64, label: &str, add: bool) -> Result<(), String> {
        let entry = self
            .runners
            .iter_mut()
            .find(|runner| runner["id"] == id)
            .unwrap();
        let labels = entry["labels"].as_array_mut().unwrap();
        if add {
            labels.push(json!({"name": label, "type": "custom"}));
        } else {
            labels.retain(|v| v["name"] != label);
        }
        Ok(())
    }

    /// Save the serialized record as GitHub would store it.
    fn publish(&mut self, pool: &Pool) -> Result<(), String> {
        self.reads
            .insert(POOL_VARIABLE.into(), serde_json::to_value(pool).unwrap());
        Ok(())
    }
}

/// A loaded or unreadable runner leaves the record; as the last one it keeps its label for jobs handed out before.
#[test]
fn queue_refresh_excludes_loaded_and_unreadable_hosts() {
    let labels = canary_labels(&json!({"first": LABEL}).to_string()).unwrap();
    for (load, reason) in [
        (Some(0.1), None),
        (Some(2.0), Some("host_overloaded")),
        (Some(DEFAULT_CPU_LOAD_THRESHOLD), Some("host_overloaded")),
        (None, Some("load_unavailable")),
    ] {
        let excluded = reason.is_some();
        let mut api = forge();
        api.load1 = load;
        api.label(7, POOL, true).unwrap();
        let observed = api.refresh(&labels, 100).unwrap();
        assert_eq!(
            observed.pool.placement(42, 100).is_err(),
            excluded,
            "host load {:?}",
            api.load1
        );
        assert_eq!(
            api.reads[POOL_VARIABLE]["runners"]
                .as_array()
                .unwrap()
                .is_empty(),
            excluded
        );
        let labels = api.runners[0]["labels"].as_array().unwrap();
        assert!(labels.iter().any(|row| row["name"] == POOL));
        assert_eq!(observed.failed(true), reason == Some("load_unavailable"));
        assert!(observed.unavailable.is_empty());
        let exclusions = serde_json::to_value(observed.excluded).unwrap();
        assert_eq!(exclusions.as_array().unwrap().len(), usize::from(excluded));
        if let Some(reason) = reason {
            assert_eq!(exclusions[0]["runner_id"], 7);
            assert_eq!(exclusions[0]["label"], LABEL);
            assert_eq!(exclusions[0]["reason"], reason);
        }
    }
}

/// A publisher without a host list admits by canary alone, as before the load rule.
#[test]
fn queue_refresh_without_a_host_list_changes_no_place() {
    let labels = canary_labels(&json!({"first": LABEL}).to_string()).unwrap();
    let mut api = forge();
    api.no_host_list = true;
    let observed = api.refresh(&labels, 100).unwrap();
    assert_eq!(observed.pool.placement(42, 100), Ok(POOL));
    assert!(observed.excluded.is_empty() && !observed.load_judged);
    assert!(!observed.failed(true));
}

/// Two labels of one computer share its reading, each host uses its own processors, and an
/// unknown label or a failed probe gives no reading.
#[test]
fn queue_load_resolves_labels_through_the_host_list() {
    let mut registry = HostRegistry::from_json_str(include_str!(
        "../../../../../docs/schemas/examples/hosts.example.json"
    ))
    .unwrap();
    let ids: Vec<_> = registry
        .hosts
        .iter()
        .filter(|host| !host.inventory_only())
        .map(|host| host.id.clone())
        .take(2)
        .collect();
    let aliases = |id: &str, names: &[&str], registry: &mut HostRegistry| {
        let host = registry.hosts.iter_mut().find(|h| h.id == id).unwrap();
        host.aliases
            .extend(names.iter().map(|&name| name.to_owned()));
    };
    aliases(&ids[0], &["slot-a", "slot-b"], &mut registry);
    aliases(&ids[1], &["slot-c"], &mut registry);
    let names = ["slot-a", "slot-b", "slot-c", "slot-unknown"];
    let sample = |id: &str, cpus: usize, load1: f64| {
        let probe: HostProbe = serde_json::from_value(json!({
            "host_id": id, "os": "linux", "mem_total_mb": 1, "mem_available_mb": 1,
            "swap_total_mb": 0, "swap_free_mb": 0, "cpus": cpus, "load1": load1,
            "load5": null, "load15": null, "psi_mem_avg10": null, "psi_cpu_avg10": null,
            "swap_in_pages": null, "ts_ms": 0,
        }))
        .unwrap();
        (id.to_owned(), Some(probe))
    };
    let probed = load::readings(registry.clone(), &names, &mut Vec::new(), |sampled| {
        let count = |id: &str| sampled.hosts.iter().filter(|h| h.id == id).count();
        assert_eq!((count(&ids[0]), count(&ids[1])), (1, 1));
        Ok(vec![sample(&ids[0], 36, 9.0), sample(&ids[1], 4, 9.0)])
    });
    let overloaded = |name: &str| load::rejection(probed.get(name)).is_some();
    assert_eq!(names.map(overloaded), [false, false, true, true]);
    let failed = load::readings(
        registry,
        &names,
        &mut Vec::new(),
        |_| Err("no probe".into()),
    );
    assert!(failed.is_empty());
}
