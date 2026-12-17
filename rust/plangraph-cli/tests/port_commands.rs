use std::io::Write;
use std::process::{Command, Stdio};

/// The cleanup caller consumes a boolean on stdout for both outcomes.
#[test]
fn review_cleanup_owner_prints_the_bridge_boolean() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("cancelled");
    for (role, expected) in [("review", "true\n"), ("implement", "false\n")] {
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["review-cleanup-owner", role, "cancelled"])
            .arg(&marker)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    }
}

/// The overflow caller serializes an optional ref as a JSON string or null.
#[test]
fn overflow_placed_base_uses_the_transferred_ref_or_pinned_head() {
    let head = "a".repeat(40);
    for (input, expected) in [
        (r#""refs/heads/fixture""#, "refs/heads/fixture"),
        (r#""""#, head.as_str()),
        ("null", head.as_str()),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["overflow-placed-base", &head])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("{expected}\n")
        );
    }
}
