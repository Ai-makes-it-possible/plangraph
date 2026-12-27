//! Keep the live-size and stress benchmark profiles separately readable.
use pyo3::prelude::*;
use std::{ffi::OsString, path::PathBuf};

/// Write a Python profile at its fixture's output path.
pub(crate) fn write_profile(profile: &Bound<'_, PyAny>, path: OsString) -> PyResult<()> {
    profile.call_method1("dump_stats", (PathBuf::from(path),))?;
    Ok(())
}

/// Keep the stress benchmark's profile beside the requested live-size profile.
pub(crate) fn lock_hold_profile_path(mut path: OsString) -> OsString {
    path.push(".lock-hold");
    path
}

/// The live-size and stress profiles are both readable at distinct output paths.
pub(crate) fn profile_uses_requested_path() {
    Python::attach(|py| -> PyResult<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("keeper.profile");
        let profile = py.import("cProfile")?.getattr("Profile")?.call0()?;
        let len = py.import("builtins")?.getattr("len")?;
        profile.call_method1("runcall", (len, [1]))?;
        let stress = lock_hold_profile_path(path.clone().into_os_string());
        assert_ne!(path.as_os_str(), stress);
        for output in [path.into_os_string(), stress] {
            write_profile(&profile, output.clone())?;
            py.import("pstats")?
                .call_method1("Stats", (output.to_str().unwrap(),))?;
        }
        Ok(())
    })
    .unwrap();
}
