//! Route run-bound Keeper commands to the test's existing pg fixture.

/// Expose the native lease command while keeping one fixture for Keeper replies.
pub(crate) fn bridge(directory: &std::path::Path) {
    pg_worker_core::executable_test_support::write_private_executable(
        directory.join("plangraph"),
        r#"#!/bin/sh
test "$1 $2 $3" = 'keeper-policy client --' || exit 89
shift 3
exec "${0%/*}/pg" "$@"
"#,
    );
}
