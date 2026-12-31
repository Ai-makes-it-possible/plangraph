//! `host.drives`: whether this computer has a host profile, and whether the profile still lists
//! its roomiest work drive. It measures the mounts and changes nothing.

use super::{Context, Observation};
use crate::{
    oversight::finding::{Severity, Signal},
    site::config::{expand, SiteConfig},
};
use pg_worker_core::{
    host_profile::{
        propose::{measure_local, unlisted_larger, Backing, Measured},
        HostProfile,
    },
    hosts::HostRegistry,
};
use std::path::Path;

pub(super) const ID: &str = "host.drives";

/// One `(subject, text)` per problem: a missing profile, a work drive with more than twice the
/// real free space of the roomiest listed one that the profile does not list, and a WSL work
/// drive whose Windows drive is unknown, so its Linux free space may be a wrong promise.
fn findings(
    host: &str,
    profile: Option<&HostProfile>,
    home: &Path,
    measured: &[Measured],
) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let named = |drive: &Measured| {
        profile.is_some_and(|profile| {
            profile.drives.iter().any(|listed| {
                listed.wsl.is_some() && Path::new(&listed.path) == drive.path.as_path()
            })
        })
    };
    for drive in measured {
        if drive.backing == Backing::Unknown && !named(drive) {
            let path = drive.path.display();
            found.push((
                format!("backing:{path}"),
                format!(
                    "{path} on {host} shows {} GiB free in Linux, but the Windows drive behind it is unknown; name its disk file in [drives.wsl]",
                    drive.free_gb
                ),
            ));
        }
    }
    let Some(profile) = profile else {
        found.push((
            "profile".into(),
            format!(
                "{host} has no host profile; run `plangraph host-profile propose {host} --write`"
            ),
        ));
        return found;
    };
    for drive in unlisted_larger(profile, home, measured) {
        let path = drive.path.display();
        found.push((
            format!("drive:{path}"),
            format!(
                "{path} has {} GiB free and is not in the profile of {host}; run `plangraph host-profile propose {host}` to see it",
                drive.real_gb()
            ),
        ));
    }
    found
}

/// The observation of one pass; every signal names one problem.
fn observation(found: Vec<(String, String)>) -> Observation {
    Observation {
        signals: found
            .into_iter()
            .map(|(subject, text)| Signal::new(&subject, Severity::Warn, &text))
            .collect(),
        data: serde_json::Value::Null,
        complete: true,
        blind: None,
    }
}

/// Compare the drives of this computer with its profile in the site's checkout.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let site = SiteConfig::load(ctx.home)?;
    let registry = expand(ctx.home, &site.paths.hosts);
    if !registry.exists() {
        return Ok(observation(Vec::new()));
    }
    let registry =
        HostRegistry::load(&registry).map_err(|error| format!("host registry: {error}"))?;
    let id = &registry.self_host().id;
    let profile = crate::site::host_profile::load_for_host(ctx.home, &site, id)?;
    Ok(observation(findings(
        id,
        profile.as_ref(),
        ctx.home,
        &measure_local(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive(path: &str, free_gb: u64) -> Measured {
        Measured {
            path: path.into(),
            free_gb,
            backing: Backing::Direct,
        }
    }

    #[test]
    fn a_missing_profile_and_an_unlisted_roomy_drive_each_give_one_warning() {
        let home = Path::new("/srv/fixture");
        let measured = [drive("/mnt/a", 100), drive("/mnt/b", 300)];
        let missing = findings("box", None, home, &measured);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].0, "profile");
        assert!(missing[0].1.contains("host-profile propose box --write"));

        let profile = HostProfile::parse(
            "host = \"box\"\n[[drives]]\npath = \"/mnt/a\"\nroles = [\"build\"]\norder = 1\n",
        )
        .unwrap();
        let found = findings("box", Some(&profile), home, &measured);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "drive:/mnt/b");
        assert!(found[0].1.contains("300 GiB free"));
        assert!(findings("box", Some(&profile), home, &[drive("/mnt/a", 100)]).is_empty());
    }

    #[test]
    fn an_unknown_windows_drive_is_named_unless_the_profile_names_its_disk() {
        let home = Path::new("/srv/fixture");
        let wsl = Measured {
            backing: Backing::Unknown,
            ..drive("/mnt/wsl/pgworkg", 333)
        };
        let found = findings("box", None, home, std::slice::from_ref(&wsl));
        let subjects: Vec<_> = found.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(subjects, ["backing:/mnt/wsl/pgworkg", "profile"]);
        let profile = HostProfile::parse(
            "host = \"box\"\n[[drives]]\npath = \"/mnt/wsl/pgworkg\"\nroles = [\"build\"]\norder = 1\n[drives.wsl]\nvhdx = 'G:\\w.vhdx'\ntask = \"attach\"\n",
        )
        .unwrap();
        assert!(findings("box", Some(&profile), home, &[wsl]).is_empty());
    }
}
