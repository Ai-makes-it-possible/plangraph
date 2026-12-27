use super::{trusted_checkout, valid_id};
use crate::host_profile::HostProfile;
use serde_json::Value;
use std::{collections::BTreeMap, fs, io, path::Path};

/// Validate the optional policy numbers in either a profile or a registry row.
pub(crate) fn valid_placement_limits(load: Option<f64>, disk_gib: Option<u64>) -> bool {
    load.is_none_or(|load| load.is_finite() && load > 0.0)
        && disk_gib.is_none_or(|gib| gib <= 100_000)
}

/// Apply checkout profiles to caps before projecting routes or constructing live requests.
/// Return per-host profile errors so placement can refuse only the affected candidates.
pub fn apply_placement_profiles(
    registry: &mut Value,
    home: &Path,
) -> Result<BTreeMap<String, String>, String> {
    let checkout = trusted_checkout(registry, home);
    let Some(hosts) = registry["hosts"].as_array_mut() else {
        return Err("missing placement registry hosts".into());
    };
    let mut failures = BTreeMap::new();
    for host in hosts {
        let Some(id) = host["id"].as_str().filter(|id| valid_id(id)) else {
            continue;
        };
        let id = id.to_owned();
        let Some(caps) = host["caps"].as_object_mut() else {
            continue;
        };
        let load = caps
            .get("max_load_per_core")
            .filter(|value| !value.is_null());
        let disk = caps.get("min_free_gb").filter(|value| !value.is_null());
        if load.is_some_and(|value| value.as_f64().is_none())
            || disk.is_some_and(|value| value.as_u64().is_none())
            || !valid_placement_limits(load.and_then(Value::as_f64), disk.and_then(Value::as_u64))
        {
            return Err(format!("invalid placement caps in registry for {id}"));
        }
        let Some(checkout) = &checkout else { continue };
        let profile = match profile(checkout, &id) {
            Ok(Some(profile)) => profile,
            Ok(None) => continue,
            Err(error) => {
                failures.insert(id, error);
                continue;
            }
        };
        if let Some(limit) = profile.limits.max_load_per_core {
            let bound = caps.get("max_load_per_core").and_then(Value::as_f64);
            caps.insert(
                "max_load_per_core".into(),
                bound.map_or(limit, |old| old.min(limit)).into(),
            );
        }
        if let Some(floor) = profile.limits.min_free_gb {
            let bound = caps.get("min_free_gb").and_then(Value::as_u64);
            caps.insert(
                "min_free_gb".into(),
                bound.map_or(floor, |old| old.max(floor)).into(),
            );
        }
        if let Some((limit, old)) = profile
            .limits
            .max_writers
            .zip(caps.get("max_writers").and_then(Value::as_u64))
        {
            caps.insert("max_writers".into(), old.min(u64::from(limit)).into());
        }
    }
    Ok(failures)
}

/// Read a host's optional profile and keep failures bound to that host.
fn profile(checkout: &Path, id: &str) -> Result<Option<HostProfile>, String> {
    let text = match fs::read_to_string(HostProfile::path_in(checkout, id)) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(format!("unreadable placement profile for {id}")),
    };
    let profile =
        HostProfile::parse(&text).map_err(|_| format!("invalid placement profile for {id}"))?;
    if profile.host != id {
        return Err(format!("placement profile host mismatch for {id}"));
    }
    Ok(Some(profile))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The same profile overlay tightens generated projections and the live typed caps reader.
    #[test]
    fn profile_limits_flow_into_registry_caps() {
        let checkout = tempfile::tempdir().unwrap();
        let profiles = checkout.path().join("configuration/hosts");
        fs::create_dir_all(&profiles).unwrap();
        fs::write(
            profiles.join("fixture.toml"),
            "host = 'fixture'\n[limits]\nmax_writers = 2\nmax_load_per_core = 0.8\nmin_free_gb = 35\n",
        ).unwrap();
        let mut registry = json!({"self":"fixture","hosts":[{
            "id":"fixture","repos":{"plangraph":{"root":checkout.path()}},
            "caps":{"max_writers":0,"max_load_per_core":1.0,"min_free_gb":15}
        }]});
        apply_placement_profiles(&mut registry, checkout.path()).unwrap();
        assert_eq!(
            registry["hosts"][0]["caps"],
            json!({"max_writers":0,"max_load_per_core":0.8,"min_free_gb":35})
        );
    }
}
