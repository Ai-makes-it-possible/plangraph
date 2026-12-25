//! Render the profile's fleet share into the user slice and move the worker services into it.

use pg_worker_core::{
    fleet_slice::{drop_in, host_threads, SLICE},
    host_profile::HostProfile,
};
use std::{fs, io, path::Path};

/// Put a worker service, and what it starts itself, into the fleet's slice.
pub(super) fn in_slice(mut service: String, profile: &HostProfile) -> String {
    if profile.fleet_share.is_some() {
        service.push_str(&format!("Slice={SLICE}\n"));
    }
    service
}

/// The slice drop-in the profile asks for; `None` without a share.
fn contents(profile: &HostProfile) -> Option<String> {
    let share = profile.fleet_share.as_ref()?;
    Some(share.slice_dropin(host_threads()))
}

/// Write or remove the slice drop-in. `true` when a file changed.
pub(super) fn apply(home: &Path, profile: &HostProfile) -> io::Result<bool> {
    let path = drop_in(home);
    match contents(profile) {
        Some(text) => super::write_changed(&path, &text),
        None => match fs::remove_file(path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        },
    }
}

/// Whether the installed slice drop-in still says what the profile says.
pub(super) fn drift(home: &Path, profile: &HostProfile) -> io::Result<Option<String>> {
    let installed = super::read_optional(&drop_in(home))?;
    Ok((installed != contents(profile).unwrap_or_default())
        .then(|| format!("{SLICE}: share drop-in missing or changed")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A profile with the given lines after its host.
    fn profile(lines: &str) -> HostProfile {
        HostProfile::parse(&format!("host = \"a-host\"\n{lines}")).unwrap()
    }

    #[test]
    fn a_share_is_rendered_and_removed_with_the_profile() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let with = profile("[fleet_share]\ntasks_max = 64\n");
        let without = profile("");
        assert_eq!(drift(home, &without).unwrap(), None);
        assert!(drift(home, &with).unwrap().is_some());
        assert!(apply(home, &with).unwrap());
        assert!(!apply(home, &with).unwrap());
        assert_eq!(drift(home, &with).unwrap(), None);
        assert_eq!(
            fs::read_to_string(drop_in(home)).unwrap(),
            "[Slice]\nCPUWeight=50\nTasksMax=64\n"
        );
        assert!(super::super::projection_paths(home).contains(&drop_in(home)));
        assert!(apply(home, &without).unwrap());
        assert!(!drop_in(home).exists());
    }

    #[test]
    fn the_services_get_their_slice_in_the_service_section() {
        let values = std::collections::BTreeMap::from([("A".to_owned(), "1".to_owned())]);
        let text = in_slice(
            super::super::drop_in_contents(&values),
            &profile("[fleet_share]\ntasks_max = 1\n"),
        );
        // systemd reads Slice= in [Service] and ignores it in [Unit].
        assert_eq!(text, "[Service]\nEnvironment=\"A=1\"\nSlice=agent.slice\n");
    }

    #[test]
    fn only_a_profile_with_a_share_moves_the_services() {
        let service = "[Service]\n".to_owned();
        assert_eq!(in_slice(service.clone(), &profile("")), service);
        let moved = in_slice(service, &profile("[fleet_share]\ntasks_max = 1\n"));
        assert_eq!(moved, "[Service]\nSlice=agent.slice\n");
    }
}
