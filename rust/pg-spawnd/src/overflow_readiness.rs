//! Rejoin placement CPU readings with the readiness record projected by the launch adapter.
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path, time::SystemTime};

const MAX_READY_AGE_SECS: i64 = 600;

/// Add CPU measurements only from a fresh record matching the admitted capacity projection.
pub(super) fn complete(directory: Option<&Path>, records: &mut BTreeMap<String, Value>) {
    let Some(directory) = directory else {
        return;
    };
    let now = DateTime::<Utc>::from(SystemTime::now());
    for (name, row) in records {
        if row["fresh"] != true
            || row["ok"] != true
            || !pg_worker_core::fleet_series::valid_host(name)
        {
            continue;
        }
        let Ok(saved) = pg_spawnd::record_file::read_json(&directory.join(format!("{name}.json")))
        else {
            continue;
        };
        let age = saved["checked_at"]
            .as_str()
            .and_then(|checked_at| DateTime::parse_from_rfc3339(checked_at).ok())
            .map(|checked_at| now.signed_duration_since(checked_at));
        if saved["host"] != name.as_str()
            || saved["ok"] != true
            || age.is_none_or(|age| {
                age < chrono::TimeDelta::zero()
                    || age > chrono::TimeDelta::seconds(MAX_READY_AGE_SECS)
            })
            || [
                "mem_available_mb",
                "disk_free_gb",
                "writer_cores",
                "work_drives",
            ]
            .iter()
            .any(|key| row[*key] != saved[*key])
        {
            continue;
        }
        for key in ["load1", "psi_cpu_avg10"] {
            if let Some(value) = saved.get(key) {
                row[key] = value.clone();
            }
        }
    }
}
