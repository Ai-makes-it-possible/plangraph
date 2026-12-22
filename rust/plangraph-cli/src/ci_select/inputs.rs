//! Repository files read by Rust builds or tests.

use pg_worker_core::ci_docs_only::{registered, registered_input};

/// Match an explicit standalone worker input.
pub(super) fn worker_input(path: &str) -> bool {
    registered()
        .filter_map(|line| line.strip_prefix("worker "))
        .any(|input| path == input)
}

/// Match explicit Rust inputs, including glob stars that span directory separators.
pub(super) fn contains(path: &str) -> bool {
    pg_worker_core::writer_docs_map::is_policy_path(path)
        || registered_input(path)
        || (path.starts_with("deploy/") && crate::deploy_manifest::scan::is_unit_name(path))
}

/// Check the glob syntax shared with the build-free Bash matcher.
#[cfg(test)]
fn registry_pattern_valid(path: &str, worker: bool) -> bool {
    let glob_valid = if worker {
        !path.contains('*')
    } else if let Some(prefix) = path.strip_suffix("/**") {
        !prefix.contains('*')
    } else {
        path.bytes().filter(|&byte| byte == b'*').count() <= 1
    };
    !path.is_empty()
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._/-*@".contains(&byte))
        && glob_valid
}

/// Guard the glob syntax shared with the build-free Bash matcher.
#[test]
fn ci_select_registry_uses_only_portable_path_patterns() {
    for entry in registered() {
        let (path, worker) = entry
            .strip_prefix("worker ")
            .map_or((entry, false), |path| (path, true));
        assert!(registry_pattern_valid(path, worker), "{entry}");
    }
}

/// A recursive glob requires a literal directory prefix.
#[test]
fn ci_select_registry_rejects_wildcards_before_recursive_globs() {
    assert!(registry_pattern_valid("a/**", false));
    assert!(registry_pattern_valid("a/*.md", false));
    assert!(!registry_pattern_valid("a/*/**", false));
    assert!(!registry_pattern_valid("a/**/**", false));
    assert!(!registry_pattern_valid("a/**", true));
}
