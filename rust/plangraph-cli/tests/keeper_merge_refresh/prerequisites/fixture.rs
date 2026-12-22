//! Reusable digest-correct spec fixture for the CLI and daemon acceptance tests.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

/// Invoke the CLI binary under test in the fixture repository.
pub fn spec(root: &Path, args: &[&str]) -> Output {
    spec_command(root, args).output().unwrap()
}

/// Build the CLI invocation so tests can supply an authenticated fixture endpoint.
pub fn spec_command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .current_dir(root)
        .env("PLANGRAPH_ENV_FILE", root.join("fixture.env"))
        .arg("spec")
        .args(args);
    command
}

/// Run Git against the private fixture and return its stdout.
pub fn git(root: &Path, args: &[&str]) -> String {
    let output = pg_worker_core::git_test_support::command(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

/// Create a pinned starting revision with the configured default branch name.
pub fn repo() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "-q", "-b", "main"]);
    git(root.path(), &["commit", "--allow-empty", "-qm", "base"]);
    root
}

/// Generate a packet by invoking the normal authoring entry point.
pub fn scaffold(root: &Path, key: &str) {
    let (_, id) = key.split_once(':').unwrap();
    let id = json!(id);
    fs::write(root.join("plan.yaml"), format!(
        "items: [{{id: {id}, title: Fixture, evidence_after_deploy: fixture, files: [src/lib.rs], checks: [{{test: 'cargo target fixture::sample', entry: src/lib.rs, result: Sample, command: sample}}]}}]\n"
    )).unwrap();
    let output = spec(root, &["start", key, ".", "plan.yaml"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Replace paired declarations and recompute the Markdown's exact card digest.
pub fn declarations(root: &Path, id: &str, entries: Option<Value>, prose: &str) {
    let spec = root.join(format!("docs/specs/{id}.md"));
    let card = root.join(format!("docs/specs/{id}.card.yaml"));
    let original_card = fs::read_to_string(&card).unwrap();
    let mut values: Value = serde_json::from_str(&original_card).unwrap();
    match entries {
        Some(entries) => values["prerequisites"] = entries,
        None => {
            values.as_object_mut().unwrap().remove("prerequisites");
        }
    }
    let bytes = values.to_string();
    let digest = |text: &str| format!("{:x}", Sha256::digest(text.as_bytes()));
    let original = fs::read_to_string(&spec).unwrap();
    let prefix = original.replace("\r\n", "\n");
    let (body, rest) = prefix.split_once("\n## Entry points\n").unwrap();
    let body = body
        .split_once("\n## Dispatch prerequisites\n")
        .map_or(body, |parts| parts.0);
    let section = if prose.is_empty() {
        String::new()
    } else {
        format!("\n## Dispatch prerequisites\n\n{prose}\n")
    };
    let markdown = format!(
        "{}{section}\n## Entry points\n{rest}",
        body.replace(&digest(&original_card), &digest(&bytes))
    );
    fs::write(card, bytes).unwrap();
    let markdown = if original.contains("\r\n") {
        markdown.replace('\n', "\r\n")
    } else {
        markdown
    };
    fs::write(spec, markdown).unwrap();
}

/// Prepare a typed packet whose item declarations and question IDs have matching prose.
pub fn govern(root: &Path, id: &str, deps: &[&str], questions: &[&str], hold: bool) {
    let mut entries = Vec::new();
    let mut lines = Vec::new();
    for key in deps {
        entries.push(json!({"kind": "item", "key": key}));
        lines.push(format!("- Item {key}"));
    }
    for id in questions {
        entries.push(json!({"kind": "operator_question", "id": id}));
        lines.push(format!("- Operator question {id}"));
    }
    entries.push(json!({"kind": "held_at_dispatch", "value": hold}));
    lines.push(format!("- Held at dispatch {hold}"));
    for id in questions {
        lines.push(format!(
            "\n## Question {id}\n\nChoose A or B. Proposed default is A."
        ));
    }
    declarations(root, id, Some(json!(entries)), &lines.join("\n"));
}
