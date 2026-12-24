//! Repository files read by Rust builds or tests.

use pg_worker_core::ci_docs_only::{registered, registered_for};

/// Match an explicit standalone worker input.
pub(super) fn worker_input(path: &str) -> bool {
    pg_worker_core::ci_docs_only::SOURCE_INPUTS.contains(&path)
        || registered()
            .filter_map(|line| line.strip_prefix("worker "))
            .any(|input| path == input)
}

/// Match a page registered for the Python database tests alone.
pub(super) fn database_page(path: &str) -> bool {
    registered().any(|line| line.strip_prefix("postgres ") == Some(path))
}

/// Match explicit Rust inputs, including glob stars that span directory separators.
pub(super) fn contains(path: &str) -> bool {
    pg_worker_core::writer_docs_map::is_policy_path(path)
        // A `postgres` page is read by Python alone.
        || registered_for(path, |tag| tag != "postgres")
        || (path.starts_with("deploy/") && crate::deploy_manifest::scan::is_unit_name(path))
}

/// Check the glob syntax shared with the build-free Bash matcher.
#[cfg(test)]
fn registry_pattern_valid(path: &str, literal: bool) -> bool {
    let glob_valid = if literal {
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
        let (path, tagged) = ["worker ", "postgres "]
            .into_iter()
            .find_map(|tag| entry.strip_prefix(tag))
            .map_or((entry, false), |path| (path, true));
        assert!(registry_pattern_valid(path, tagged), "{entry}");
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

/// Both embedded inputs select every native consumer and the standalone worker.
#[test]
fn docs_only_input_edits_select_all_native_consumers() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for input in pg_worker_core::ci_docs_only::SOURCE_INPUTS {
        assert!(worker_input(input), "{input}");
        let paths = vec![input.to_owned()];
        let packages = crate::fast_check_packages::packages(&root, &paths, false, false).unwrap();
        for name in ["pg-worker-core", "pg-policy", "plangraph-cli"] {
            assert!(
                packages.iter().any(|pkg| pkg.name == name),
                "{input}: {name}"
            );
        }
        assert!(packages.iter().any(|pkg| pkg.standalone), "{input}");
    }
}
