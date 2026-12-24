//! `host.fleet_share`: whether this computer's fleet slice enforces the share its host profile
//! states. It reads the installed drop-in and the slice's live cgroup files; it changes nothing.

use super::{Context, Observation};
use crate::{
    oversight::finding::{Severity, Signal},
    site::config::{expand, SiteConfig},
};
use pg_worker_core::{
    fleet_slice::{drop_in, host_threads, SLICE},
    host_profile::HostProfile,
    hosts::HostRegistry,
};
use std::path::Path;

pub(super) const ID: &str = "host.fleet_share";

/// Where the slice differs from the profile's share. `manager` is the user manager's cgroup.
/// A profile without a share states no limit and yields nothing.
fn differences(
    profile: &HostProfile,
    home: &Path,
    manager: &Path,
    threads: u32,
) -> Result<Vec<(String, String)>, String> {
    let Some(share) = &profile.fleet_share else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    let installed = std::fs::read_to_string(drop_in(home)).unwrap_or_default();
    if installed != share.slice_dropin(threads) {
        found.push((
            "drop-in".to_owned(),
            format!("{SLICE} share drop-in is missing or changed; run host-sync"),
        ));
    }
    let controllers = std::fs::read_to_string(manager.join("cgroup.controllers"))
        .map_err(|error| format!("user manager controllers unreadable: {}", error.kind()))?;
    for text in share.read_back(&manager.join(SLICE), &controllers, threads) {
        let property = text.split([' ', '=']).next().unwrap_or_default().to_owned();
        found.push((property, format!("{SLICE}: {text}")));
    }
    Ok(found)
}

/// The observation of one pass; every signal names one property.
fn observation(found: Vec<(String, String)>) -> Observation {
    Observation {
        signals: found
            .into_iter()
            .map(|(property, text)| Signal::new(&property, Severity::Warn, &text))
            .collect(),
        data: serde_json::Value::Null,
        complete: true,
        blind: None,
    }
}

/// Compare the slice of this computer with its profile in the site's checkout.
#[cfg(target_os = "linux")]
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let site = SiteConfig::load(ctx.home)?;
    let registry = expand(ctx.home, &site.paths.hosts);
    if !registry.exists() {
        return Ok(observation(Vec::new()));
    }
    let registry =
        HostRegistry::load(&registry).map_err(|error| format!("host registry: {error}"))?;
    let id = &registry.self_host().id;
    let Some(profile) = crate::site::host_profile::load_for_host(ctx.home, &site, id)? else {
        return Ok(observation(Vec::new()));
    };
    let manager = pg_worker_core::fleet_slice::manager_cgroup();
    differences(&profile, ctx.home, &manager, host_threads()).map(observation)
}

/// Only Linux, WSL included, has the slice.
#[cfg(not(target_os = "linux"))]
pub(super) fn evaluate(_: &Context<'_>) -> Result<Observation, String> {
    Ok(observation(Vec::new()))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn the_read_back_names_the_drop_in_and_each_property_that_differs() {
        let home = tempfile::tempdir().unwrap();
        let manager = tempfile::tempdir().unwrap();
        let profile = HostProfile::parse(
            "host = \"a-host\"\n[fleet_share]\nmemory_max_mb = 1\ntasks_max = 9\n",
        )
        .unwrap();
        let slice = manager.path().join(SLICE);
        std::fs::create_dir(&slice).unwrap();
        std::fs::write(manager.path().join("cgroup.controllers"), "cpu memory\n").unwrap();
        std::fs::write(slice.join("cpu.weight"), "50\n").unwrap();
        std::fs::write(slice.join("memory.max"), "max\n").unwrap();
        let found = differences(&profile, home.path(), manager.path(), 4).unwrap();
        let subjects: Vec<_> = found.iter().map(|(subject, _)| subject.as_str()).collect();
        assert_eq!(subjects, ["drop-in", "MemoryMax", "TasksMax"]);
        assert!(found[2].1.contains("pids controller"), "{found:?}");

        let path = drop_in(home.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let share = profile.fleet_share.as_ref().unwrap();
        std::fs::write(path, share.slice_dropin(4)).unwrap();
        std::fs::write(slice.join("memory.max"), "1048576\n").unwrap();
        std::fs::write(manager.path().join("cgroup.controllers"), "cpu memory pids").unwrap();
        std::fs::write(slice.join("pids.max"), "9\n").unwrap();
        let found = differences(&profile, home.path(), manager.path(), 4).unwrap();
        assert_eq!(found, []);

        let none = HostProfile::parse("host = \"a-host\"\n").unwrap();
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            differences(&none, home.path(), empty.path(), 4).unwrap(),
            []
        );
    }
}
