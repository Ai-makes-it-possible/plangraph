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
    // Every component counts, and one that is no number makes the version unreadable.
    let version = |text: &str| {
        let parts: Option<Vec<u32>> = text.split('.').map(|part| part.parse().ok()).collect();
        parts.filter(|parts| parts.len() >= 2)
    };
    built == local
        || matches!((version(built), version(local)), (Some(built), Some(local)) if built <= local)
}

/// A name that stays one file of the binary directory and one word of the command to the canary;
/// `release` is the receipt of a staged release.
fn is_program_name(name: &str) -> bool {
    let stem = name
        .strip_suffix(std::env::consts::EXE_SUFFIX)
        .unwrap_or(name);
    !stem.is_empty()
        && !stem.starts_with('-')
        && stem != "release"
        && stem
            .chars()
            .all(|char| char.is_ascii_alphanumeric() || char == '-' || char == '_')
}

/// Refuse a set of another revision, another machine or a newer C library, or one that names
/// a file that is no program.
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
    if let Some(name) = index.programs.keys().find(|name| !is_program_name(name)) {
        return Err(format!("the set names {name:?}, which is no program name"));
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
        assert!(!runs_on("2.39.1", "2.39"));
        assert!(!runs_on("2.39.x", "2.39"));
        assert!(!runs_on("2", "2.39"));
        assert!(runs_on("2.3.6", "2.39"));
    }
}
