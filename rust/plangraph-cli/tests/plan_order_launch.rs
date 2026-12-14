#![cfg(unix)]

use serde_json::{json, Value};
use std::fs;
use std::process::Command;

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

/// Capture the real CLI request at the spawner boundary.
fn launch(kind: &str, card: Value) -> (String, Value, Value) {
    let dir = tempfile::tempdir().unwrap();
    let card_path = dir.path().join("card.json");
    let prompt = dir.path().join("brief.md");
    let mock = dir.path().join("spawner");
    fs::write(&card_path, card.to_string()).unwrap();
    fs::write(&prompt, "Read the batch brief.").unwrap();
    fs::write(
        &mock,
        r#"for arg do
    case "$arg" in @*) cp "${arg#@}" "$CAPTURE.card" ;; esac
done
printf '%s\n' "$@" > "$CAPTURE"
case "$*" in
    *"--role implement"*) printf '%s\n' '{"run_id":"run-writer","status":"running","host":"worker","chosen_leg":{"harness":"agy"}}' ;;
    *"--role review"*) printf '%s\n' '{"seat_group":"seats-example","seats":[{"run_id":"run-seat","status":"running"}]}' ;;
    *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    let capture = dir.path().join("args");
    let out = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["launch", kind, "--card"])
        .arg(&card_path)
        .arg("--prompt-file")
        .arg(prompt)
        .env("PLANGRAPH_SPAWNER_CMD", format!("sh {}", mock.display()))
        .env("CAPTURE", &capture)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let args = fs::read_to_string(&capture).unwrap();
    let sent = fs::read(capture.with_extension("card")).unwrap();
    (
        args,
        serde_json::from_slice(&out.stdout).unwrap(),
        serde_json::from_slice(&sent).unwrap(),
    )
}

#[test]
fn agy_writer_uses_spawner_placement_without_a_host_or_leg_pin() {
    let repo = tempfile::tempdir().unwrap();
    let (args, receipt, sent) = launch(
        "writer",
        json!({"repo":repo.path(), "head":HEAD, "item_keys":["demo:ONE","demo:TWO"]}),
    );
    assert!(args.contains("\n--role\nimplement\n"));
    assert!(args.contains("\n--cwd\n"));
    assert!(!args.contains("--host") && !args.contains("--leg"));
    assert_eq!(sent["item_keys"], json!(["demo:ONE", "demo:TWO"]));
    assert_eq!(sent["head"], HEAD);
    assert_eq!(receipt["host"], "worker");
    assert_eq!(receipt["chosen_leg"]["harness"], "agy");
}

#[test]
fn a_seat_start_passes_both_part_keys_and_the_exact_head_to_the_spawner() {
    let repo = tempfile::tempdir().unwrap();
    let (args, receipt, sent) = launch(
        "seat",
        json!({"item":"demo:ONE","item_keys":["demo:ONE","demo:TWO"],
            "diff_ref":{"repo":repo.path(),"base":"HEAD~1","head":HEAD}}),
    );
    assert!(args.contains("\n--role\nreview\n"));
    assert!(args.contains("\n--seats\n"));
    assert!(!args.contains("--cwd") && !args.contains("--host") && !args.contains("--leg"));
    assert_eq!(sent["item_keys"], json!(["demo:ONE", "demo:TWO"]));
    assert_eq!(sent["diff_ref"]["head"], HEAD);
    assert_eq!(receipt["seats"][0]["run_id"], "run-seat");
}
