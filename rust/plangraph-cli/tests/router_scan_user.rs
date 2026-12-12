use std::fs;
use std::path::Path;
use std::process::{Command, Output};

/// Search explicit transcripts through the router command.
fn search(needles: &[&str], transcripts: &[&Path]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["router", "scan-user"])
        .args(needles)
        .arg("--")
        .args(transcripts)
        .output()
        .unwrap()
}

/// Match separator and case variants in user turns and report their physical lines.
#[test]
fn finds_both_variants_only_in_user_turns() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.jsonl");
    fs::write(
        &path,
        concat!(
            r#"{"type":"assistant","message":{"content":"plan-order"}}"#, "\n",
            r#"{"type":"user","message":{"content":"Use plan order."}}"#, "\n",
            r#"{"type":"user","isSidechain":true,"message":{"content":"plan order"}}"#, "\n",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"plan-order"}]}}"#, "\n",
            r#"{"type":"user","turnOrigin":"peer","message":{"content":"plan-order"}}"#, "\n",
            r#"{"type":"user","isCompactSummary":true,"message":{"content":"plan-order"}}"#, "\n",
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"Use Plan_Order."}}"#, "\n",
        ),
    )
    .unwrap();
    let output = search(&["plan-order"], &[&path]);
    assert!(output.status.success(), "{output:?}");
    let path = serde_json::json!(path);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{path}:2\n{path}:7\n")
    );
}

/// A miss names every needle and transcript, while incomplete input produces a diagnostic.
#[test]
fn reports_absence_only_after_all_inputs_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.jsonl");
    let second = dir.path().join("second.jsonl");
    fs::write(&first, "{}\n").unwrap();
    fs::write(&second, "{}\n").unwrap();
    let output = search(&["plan-order", "landing"], &[&first, &second]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!(
            "not found; needles tried: [\"plan-order\",\"landing\"]; transcripts: {}\n",
            serde_json::json!([first, second])
        )
    );
    fs::write(&second, "{incomplete").unwrap();
    for missing in [false, true] {
        if missing {
            fs::remove_file(&second).unwrap();
        }
        let output = search(&["plan-order"], &[&first, &second]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("second.jsonl"));
    }
}

/// Rulings that claim transcript absence must quote the scope reported by the scanner.
#[test]
fn ruling_requires_the_absence_report_with_its_search_scope() {
    let dir = tempfile::tempdir().unwrap();
    let ruling = dir.path().join("ruling.md");
    for (claim, expected) in [
        ("no such operator sentence", 2),
        (
            "not found; needles tried: []; transcripts: [\"fixture.jsonl\"]",
            2,
        ),
        (
            "not found; needles tried: [\"plan-order\"]; transcripts: [\"fixture.jsonl\"]",
            0,
        ),
    ] {
        fs::write(&ruling, format!("Transcript absence: {claim}\n")).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["router", "ruling-row"])
            .arg(&ruling)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(expected), "{output:?}");
    }
}
