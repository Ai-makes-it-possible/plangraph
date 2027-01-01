//! Admission of a build against the build holds of the filesystems it uses.
use super::{path_device, require_capacity_on};
use std::{env, ffi::OsString, io, path::Path};

/// The checkout a build runs in, named by the caller of every build admission: a hold on its
/// filesystem refuses the build.
#[derive(Clone, Copy, Debug)]
pub enum Checkout<'a> {
    /// The build runs in this directory.
    At(&'a Path),
    /// No checkout takes part in the build, for the reason the caller states.
    Absent(&'static str),
}

impl Checkout<'_> {
    /// The device this checkout adds to the places of a build: `Some(None)` when it cannot be
    /// read (any hold then refuses), `None` when there is no checkout.
    fn place(self) -> Option<Option<u64>> {
        match self {
            Checkout::At(path) => Some(path_device(path)),
            Checkout::Absent(_) => None,
        }
    }
}

/// Apply pressure admission, on the state directory of the environment that `lookup` reads, to
/// a build that uses only the devices in `places`.
pub(crate) fn admit_on_with(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    places: &[Option<u64>],
) -> io::Result<()> {
    crate::cleanup_policy::site_state_from(lookup)
        .map_or(Ok(()), |state| require_capacity_on(&state, places))
}

/// The devices of the build folder of `primary` and of its pool: a relocated folder may lie on
/// another filesystem than the mount that holds the link.
pub(crate) fn placement_devices(primary: &Path) -> Vec<Option<u64>> {
    let mut places = vec![path_device(primary)];
    if let Ok(pool) = crate::cargo_pool::pool_root(primary) {
        places.push(path_device(&pool));
    }
    places
}

/// Admit a build placed on `placement`, with its temp folder from the environment that
/// `lookup` reads and the `checkout` the caller names. A placement without a recorded device
/// is read from its folder; relocated build and pool folders count with their own devices.
pub(crate) fn admit_placement_with(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    placement: &crate::cargo_build_target::Placement,
    checkout: Checkout<'_>,
) -> io::Result<()> {
    let mut own: Vec<Option<u64>> = placement.device.map(Some).into_iter().collect();
    own.extend(placement_devices(&placement.primary));
    own.extend(checkout.place());
    admit_devices_with(lookup, &own)
}

/// Admit a start that uses the devices in `own` and the temp folder of the environment that
/// `lookup` reads. A start places its checkout in `own`.
pub(crate) fn admit_devices_with(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    own: &[Option<u64>],
) -> io::Result<()> {
    let temp = lookup("TMPDIR")
        .filter(|value| !value.is_empty())
        .map_or_else(env::temp_dir, Into::into);
    let mut places = own.to_vec();
    places.push(path_device(&temp));
    admit_on_with(lookup, &places)
}

/// [`admit_placement_with`] in the process environment.
pub(crate) fn admit_placement(
    placement: &crate::cargo_build_target::Placement,
    checkout: Checkout<'_>,
) -> io::Result<()> {
    admit_placement_with(&|key| env::var_os(key), placement, checkout)
}

/// Refuse a held temp folder or checkout, or an unreadable record, before any drive is chosen,
/// so that a refused build takes no round-robin turn.
pub(crate) fn admit_beforehand(
    lookup: &dyn Fn(&str) -> Option<OsString>,
    checkout: Checkout<'_>,
) -> io::Result<()> {
    let own: Vec<_> = checkout.place().into_iter().collect();
    admit_devices_with(lookup, &own)
}
