//! The index of a kept release set, and whether a host may run what it names.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The file of a set that names what it was built from and for.
pub(in super::super) const INDEX: &str = "set.json";

/// What a kept set holds and what it needs from the computer that runs it.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Index {
    pub(in super::super) schema: u8,
    pub(in super::super) head: String,
    pub(in super::super) target: String,
    /// The GNU C library of the build computer; empty on a target without one.
    pub(in super::super) c_library: String,
    /// The sha256 of every program, by file name.
    pub(in super::super) programs: BTreeMap<String, String>,
}

/// The C library this computer runs.
pub(in super::super) fn c_library() -> String {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: glibc returns a pointer to a static, terminated version string.
        unsafe { std::ffi::CStr::from_ptr(libc::gnu_get_libc_version()) }
            .to_string_lossy()
            .into_owned()
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        String::new()
    }
}

/// Programs run on the C library they were built with and on newer ones.
fn runs_on(built: &str, local: &str) -> bool {
    let version = |text: &str| {
        let mut parts = text.split('.').map(|part| part.parse::<u32>().ok());
        Some((parts.next()??, parts.next()??))
    };
    built == local
        || matches!((version(built), version(local)), (Some(built), Some(local)) if built <= local)
}

/// Refuse a set of another revision, another machine or a newer C library.
pub(super) fn check_identity(index: &Index, head: &str) -> Result<(), String> {
    let (target, local) = (env!("PLANGRAPH_TARGET"), c_library());
    if index.schema != 1 {
        return Err(format!("the set has the unknown schema {}", index.schema));
    }
    if index.head != head {
        return Err(format!(
            "the set is of commit {}, not of {head}",
            index.head
        ));
    }
    if index.target != target {
        return Err(format!(
            "the set is for target {}, this host is {target}",
            index.target
        ));
    }
    if !runs_on(&index.c_library, &local) {
        return Err(format!(
            "the set needs C library {}, this host has {local}",
            index.c_library
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::runs_on;

    /// An equal or older build library is accepted; a newer or unreadable one is not.
    #[test]
    fn programs_run_on_their_own_and_newer_c_libraries() {
        assert!(runs_on("2.39", "2.39"));
        assert!(runs_on("2.9", "2.39"));
        assert!(runs_on("", ""));
        assert!(!runs_on("2.40", "2.39"));
        assert!(!runs_on("3.0", "2.39"));
        assert!(!runs_on("unknown", "2.39"));
        assert!(!runs_on("", "2.39"));
    }
}
