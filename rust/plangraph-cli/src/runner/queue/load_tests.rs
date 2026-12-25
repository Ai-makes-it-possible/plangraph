use super::*;
use crate::runner::queue::load::LoadReading;
use pg_worker_core::host_probe::DEFAULT_CPU_LOAD_THRESHOLD;

impl PoolWriter for Fake {
    /// Supply the fixture's load reading for the authenticated label.
    fn load_readings(&mut self, labels: &[&str]) -> BTreeMap<String, LoadReading> {
        labels
            .iter()
            .filter_map(|&label| {
                Some((
                    label.to_owned(),
                    LoadReading::new(self.load1, 1, DEFAULT_CPU_LOAD_THRESHOLD)?,
                ))
            })
            .collect()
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

/// A formerly admitted runner keeps its queue label only with a usable, low reading.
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
        let observed = refresh(&mut api, 42, POOL, &labels, &[11], || 100).unwrap();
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
        assert_eq!(labels.iter().any(|row| row["name"] == POOL), !excluded);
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
