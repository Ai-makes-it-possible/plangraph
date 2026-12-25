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

/// What differs, by property, and why the rest of the slice could not be read.
type Found = (Vec<(String, String)>, Option<String>);

/// Where the slice differs from the profile's share. `manager` is the user manager's cgroup.
/// A profile without a share states no limit and yields nothing.
fn differences(profile: &HostProfile, home: &Path, manager: &Path, threads: u32) -> Found {
    let Some(share) = &profile.fleet_share else {
        return Default::default();
    };
    let mut found = Vec::new();
    let installed = std::fs::read_to_string(drop_in(home)).unwrap_or_default();
    if installed != share.slice_dropin(threads) {
        found.push((
            "drop-in".to_owned(),
            format!("{SLICE} share drop-in is missing or changed; run host-sync"),
        ));
    }
    let controllers = match std::fs::read_to_string(manager.join("cgroup.controllers")) {
        Ok(controllers) => controllers,
        Err(error) => {
            let reason = format!("user manager controllers unreadable: {}", error.kind());
            return (found, Some(reason));
        }
    };
    for text in share.read_back(&manager.join(SLICE), &controllers, threads) {
        let property = text.split([' ', '=']).next().unwrap_or_default().to_owned();
        found.push((property, format!("{SLICE}: {text}")));
    }
    (found, None)
}

/// The observation of one pass; every signal names one property.
fn observation((found, blind): Found) -> Observation {
    Observation {
        signals: found
            .into_iter()
            .map(|(property, text)| Signal::new(&property, Severity::Warn, &text))
            .collect(),
        data: serde_json::Value::Null,
        complete: blind.is_none(),
        blind,
    }
}

/// Compare the slice of this computer with its profile in the site's checkout.
#[cfg(target_os = "linux")]
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    evaluate_in(ctx, &pg_worker_core::fleet_slice::manager_cgroup())
}

/// `evaluate` with the user manager's cgroup at `manager`.
#[cfg(target_os = "linux")]
fn evaluate_in(ctx: &Context<'_>, manager: &Path) -> Result<Observation, String> {
    let site = SiteConfig::load(ctx.home)?;
    let registry = expand(ctx.home, &site.paths.hosts);
    if !registry.exists() {
        return Ok(observation(Default::default()));
    }
    let registry =
        HostRegistry::load(&registry).map_err(|error| format!("host registry: {error}"))?;
    let id = &registry.self_host().id;
    let Some(profile) = crate::site::host_profile::load_for_host(ctx.home, &site, id)? else {
        return Ok(observation(Default::default()));
    };
    let found = differences(&profile, ctx.home, manager, host_threads());
    Ok(observation(found))
}

/// Only Linux, WSL included, has the slice.
#[cfg(not(target_os = "linux"))]
pub(super) fn evaluate(_: &Context<'_>) -> Result<Observation, String> {
    Ok(observation(Default::default()))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::oversight::{
        config::{Config, BUILTIN},
        probe_fake::FakeProbe,
    };

    /// One pass for `home`, with the user manager's cgroup at `manager`.
    fn pass(home: &Path, manager: &Path) -> Observation {
        let config = Config::parse(BUILTIN).unwrap();
        let ctx = Context {
            check: config.check.iter().find(|row| row.id == ID).unwrap(),
            config: &config,
            probe: &FakeProbe::default(),
            env: &Default::default(),
            home,
            host: "code",
            roles: &Default::default(),
            prior: serde_json::Value::Null,
            now: 0,
            heartbeat_age: None,
        };
        evaluate_in(&ctx, manager).unwrap()
    }

    /// The properties a pass names.
    fn subjects(pass: &Observation) -> Vec<&str> {
        pass.signals.iter().map(|s| s.subject.as_str()).collect()
    }

    /// Write `text` to `path` under `home`, with its folders.
    fn put(home: &Path, path: &str, text: &str) {
        let path = home.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn a_pass_looks_up_this_hosts_profile_and_names_drift_it_cannot_read_past() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let manager = tempfile::tempdir().unwrap();
        let manager = manager.path();
        put(
            home,
            ".config/plangraph/site.toml",
            "[paths]\ncheckout = \"~/checkout\"\nhosts = \"~/hosts.json\"\n",
        );
        assert_eq!(subjects(&pass(home, manager)), Vec::<&str>::new());
        let registry = include_str!("../../../../../docs/schemas/examples/hosts.example.json");
        put(home, "hosts.json", registry);
        assert_eq!(subjects(&pass(home, manager)), Vec::<&str>::new());
        put(
            home,
            "checkout/configuration/hosts/code.toml",
            "host = \"code\"\n[fleet_share]\ntasks_max = 9\n",
        );
        put(manager, "cgroup.controllers", "cpu pids\n");
        let read = pass(home, manager);
        assert_eq!(subjects(&read), ["drop-in", SLICE]);
        assert!(read.complete && read.blind.is_none());

        std::fs::remove_file(manager.join("cgroup.controllers")).unwrap();
        let unread = pass(home, manager);
        assert_eq!(subjects(&unread), ["drop-in"]);
        assert!(!unread.complete);
        let reason = unread.blind.unwrap();
        assert!(reason.contains("controllers unreadable"), "{reason}");
    }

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
        let (found, _) = differences(&profile, home.path(), manager.path(), 4);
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
        let found = differences(&profile, home.path(), manager.path(), 4);
        assert_eq!(found, (vec![], None));

        let none = HostProfile::parse("host = \"a-host\"\n").unwrap();
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            differences(&none, home.path(), empty.path(), 4),
            (vec![], None)
        );
    }
}
