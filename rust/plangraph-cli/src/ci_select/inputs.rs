//! Repository files read by Rust builds or tests.

const REGISTRY: &str = include_str!("rust-inputs.txt");

/// Read the same path patterns that the workflow checks before building Rust.
fn registered() -> impl Iterator<Item = &'static str> {
    REGISTRY
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// Match an explicit standalone worker input.
pub(super) fn worker_input(path: &str) -> bool {
    registered()
        .filter_map(|line| line.strip_prefix("worker "))
        .any(|input| path == input)
}

/// Match explicit Rust inputs, including glob stars that span directory separators.
pub(super) fn contains(path: &str) -> bool {
    pg_worker_core::writer_docs_map::is_policy_path(path)
        || registered().any(|line| {
            let pattern = line.strip_prefix("worker ").unwrap_or(line);
            if let Some(prefix) = pattern.strip_suffix("/**") {
                path.strip_prefix(prefix)
                    .is_some_and(|tail| tail.starts_with('/'))
            } else if let Some((prefix, suffix)) = pattern.split_once('*') {
                path.strip_prefix(prefix)
                    .is_some_and(|tail| tail.ends_with(suffix))
            } else {
                path == pattern
            }
        })
        || (path.starts_with("deploy/") && crate::deploy_manifest::scan::is_unit_name(path))
}

/// Guard the glob syntax shared with the build-free Bash matcher.
#[test]
fn ci_select_registry_uses_only_portable_path_patterns() {
    for entry in registered() {
        let (path, worker) = entry
            .strip_prefix("worker ")
            .map_or((entry, false), |path| (path, true));
        assert!(
            !path.is_empty()
                && path
                    .bytes()
                    .all(|byte| { byte.is_ascii_alphanumeric() || b"._/-*@".contains(&byte) }),
            "{entry}"
        );
        let stars = path.bytes().filter(|&byte| byte == b'*').count();
        assert!(
            stars <= 1 || (stars == 2 && path.ends_with("/**")),
            "{entry}"
        );
        assert!(!worker || stars == 0, "{entry}");
    }
}
