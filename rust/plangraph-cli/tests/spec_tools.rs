use std::fs;
use std::path::Path;
use std::process::Output;

use prerequisite_fixture::{repo as fixture_repo, spec};

/// Start a spec from one YAML item, preserving its link and identifying missing design inputs.
#[test]
fn spec_start_generates_rows_and_names_missing_inputs() {
    let repo = fixture_repo();
    let root = repo.path();
    let plan = "items:\n- id: SAMPLE\n  title: Keep the fixture\n  evidence_after_deploy: no deploy needed for the fixture\n  files: [src/lib.rs]\n  checks:\n  - test: 'cargo target fixture::keeps_input'\n    entry: src/lib.rs::keep_input\n    result: Input remains available\n    command: cargo test --test fixture keeps_input\n- id: DRAFT\n  title: Fill in the design\n";
    fs::write(root.join("plan.yaml"), plan).unwrap();
    let args = ["start", "demo:SAMPLE", ".", "plan.yaml"];
    for _ in 0..2 {
        let result = spec(root, &args);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let markdown = fs::read_to_string(root.join("docs/specs/SAMPLE.md")).unwrap();
    let digest = pg_sha(plan);
    assert!(markdown.contains(&format!("plan.yaml#SAMPLE SHA-256 {digest}")));
    assert!(markdown.contains("X1. E1, changed. cargo target fixture::keeps_input"));
    let tree = fs::read_to_string(root.join("docs/specs/SAMPLE.tree.tsv")).unwrap();
    assert!(tree.contains("src/lib.rs\twrite\tyes\tE1\tpredicted"));
    let rendered = spec(root, &["render", "demo:SAMPLE"]);
    assert!(
        rendered.status.success(),
        "{}",
        String::from_utf8_lossy(&rendered.stderr)
    );

    let result = spec(root, &["start", "demo:DRAFT", ".", "plan.yaml"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let draft = fs::read_to_string(root.join("docs/specs/DRAFT.md")).unwrap();
    assert!(draft.contains("Name the files and entry points"));
    assert!(draft.contains("Name the checks and observable results"));
    assert!(!draft.contains("- X1."));
}

/// Link both references with one edit while preserving the existing multiline note.
#[test]
fn spec_start_links_keeper_references_without_replacing_the_note() {
    prerequisite_fixture::check_reference_link();
}

/// Compute the digest independently over the exact plan document bytes.
fn pg_sha(plan: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(plan.as_bytes()))
}

const GOLDEN: [&str; 5] = [
    "FIX-ROUND-RESUME-THROUGH-SPAWNER",
    "LE-WRITER-RESPAWN-STARTS-FRESH-SESSION",
    "FLOW-SNAPSHOT-COLLECTOR",
    "LE-ATTEMPT-ROWS-MISSING-ON-MOST-SPAWN-PATHS",
    "LE-CI-FLAKE-ENTRY-REPLAY",
];

/// Resolve the repository holding the five approved historical spec fixtures.
fn fixture_root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

/// Render with a fresh run suffix and compare the packet across every role and round.
#[test]
fn spec_render_keeps_the_five_golden_packets_stable() {
    let tmp = tempfile::tempdir().unwrap();
    let findings = tmp.path().join("findings.txt");
    fs::write(&findings, "HIGH: fixture finding\n").unwrap();
    for key in GOLDEN {
        let first = spec(fixture_root(), &["render", key]);
        assert!(
            first.status.success(),
            "{key}: {}",
            String::from_utf8_lossy(&first.stderr)
        );
        let next = spec(
            fixture_root(),
            &[
                "render",
                key,
                "--round",
                "2",
                "--findings",
                findings.to_str().unwrap(),
            ],
        );
        assert!(
            next.status.success(),
            "{key}: {}",
            String::from_utf8_lossy(&next.stderr)
        );
        let first: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
        let next: serde_json::Value = serde_json::from_slice(&next.stdout).unwrap();
        let packet = first["item_packet"].as_str().unwrap();
        assert_eq!(next["item_packet"], packet);
        for (role, prefix) in [
            ("writer", "# Writer brief"),
            ("review", "# Review brief"),
            ("fix_round", "# Fix-round brief"),
        ] {
            for output in [&first, &next] {
                let brief = output[role].as_str().unwrap();
                let suffix = brief
                    .strip_prefix(prefix)
                    .unwrap()
                    .strip_prefix("\n\n")
                    .unwrap()
                    .strip_prefix(packet)
                    .unwrap();
                assert!(suffix.starts_with("## Run values\n\nBASE: "));
            }
            assert!(next[role]
                .as_str()
                .unwrap()
                .contains("ROUND: 2\n\n## Findings\n\nHIGH: fixture finding\n"));
        }
        assert_eq!(first["digests"], next["digests"]);
        for (kind, extension) in [("spec", "md"), ("card", "card.yaml"), ("tree", "tree.tsv")] {
            let content =
                fs::read_to_string(fixture_root().join(format!("docs/specs/{key}.{extension}")))
                    .unwrap();
            assert_eq!(first["digests"][kind], pg_sha(&content));
        }
    }
}

/// Name the offending row for duplicates, dangling links, uncovered pairs and bad digests.
#[test]
fn spec_render_rejects_invalid_rows_and_digests() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("docs/specs");
    fs::create_dir_all(&dir).unwrap();
    let key = GOLDEN[0];
    for ext in ["md", "tree.tsv", "card.yaml"] {
        let name = format!("{key}.{ext}");
        fs::write(
            dir.join(&name),
            fs::read(fixture_root().join("docs/specs").join(&name)).unwrap(),
        )
        .unwrap();
    }
    let spec_path = dir.join(format!("{key}.md"));
    let original = fs::read_to_string(&spec_path).unwrap();
    let tree_path = dir.join(format!("{key}.tree.tsv"));
    let tree = fs::read_to_string(&tree_path).unwrap();
    let card = fs::read_to_string(dir.join(format!("{key}.card.yaml"))).unwrap();
    let variants = [
        (original.replace("- E2.", "- E1."), "E1: duplicate row"),
        (
            original.replace("| I1 | E1 |", "| I1 | E99 |"),
            "I1: dangling link E99",
        ),
        (
            original.replace("| X1 |", "|  |"),
            "B1: uncovered pair B1/E1",
        ),
        (
            original.replace("| X1 |", "| X3 |"),
            "B1: uncovered pair B1/E1: X3",
        ),
        (
            original.replace("| B1 | E1 |", "| B1 | E1 E2 |"),
            "B1: uncovered pair B1/E2",
        ),
        (
            original.replace("| X1 |", "| judged: review the witness |"),
            "B1: judged criterion needs a reason, pass condition and evidence",
        ),
        (
            original.replace(
                "cargo target native_resume_route::",
                "cargo target native_resume_route:",
            ),
            "X1: malformed test id",
        ),
        (
            original.replace(&pg_sha(&tree), &"0".repeat(64)),
            "tree SHA-256: digest mismatch",
        ),
        (
            original.replace(&pg_sha(&card), &"0".repeat(64)),
            "card SHA-256: digest mismatch",
        ),
    ];
    for (broken, diagnostic) in variants {
        fs::write(&spec_path, broken).unwrap();
        let result = spec(tmp.path(), &["render", key]);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && stderr.contains(diagnostic),
            "expected {diagnostic}, got {stderr}"
        );
    }
    let broken_tree = tree.replacen("\tE1 E2\t", "\tE99\t", 1);
    fs::write(&tree_path, &broken_tree).unwrap();
    fs::write(
        &spec_path,
        original.replace(&pg_sha(&tree), &pg_sha(&broken_tree)),
    )
    .unwrap();
    let result = spec(tmp.path(), &["render", key]);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success()
            && stderr.contains("tree row 2")
            && stderr.contains("dangling link E99"),
        "{stderr}"
    );
}

#[path = "keeper_merge_refresh/prerequisites/fixture.rs"]
mod prerequisite_fixture;

/// Refuse disagreement, invalid typed entries and declarations outside the section.
#[test]
fn spec_render_checks_dispatch_prerequisites() {
    use prerequisite_fixture::{declarations, govern, repo, scaffold};
    use serde_json::json;
    let repo = repo();
    let root = repo.path();
    scaffold(root, "demo:SAMPLE");
    let flags = ["render", "demo:SAMPLE", "--strict"];
    assert!(spec(root, &flags).status.success());
    let path = root.join("docs/specs/SAMPLE.md");
    let crlf = fs::read_to_string(&path).unwrap().replace('\n', "\r\n");
    fs::write(&path, crlf).unwrap();
    govern(root, "SAMPLE", &["demo:FIRST"], &["Q1"], true);
    let mut markdown = fs::read_to_string(&path).unwrap();
    markdown.push_str("\n## Background\n\n- Item demo:EXAMPLE is a background example.\n");
    fs::write(path, markdown).unwrap();
    assert!(spec(root, &flags).status.success());
    let hold = json!({"kind":"held_at_dispatch","value":false});
    let dep = json!({"kind":"item","key":"demo:FIRST"});
    let question = json!({"kind":"operator_question","id":"Q1"});
    let false_hold = "- Held at dispatch false";
    for (entries, prose) in [
        (json!([hold]), "- Held at dispatch true"),
        (json!([hold]), "- Item demo:FIRST\n- Held at dispatch false"),
        (json!([dep, hold]), false_hold),
        (
            json!([dep, dep, hold]),
            "- Item demo:FIRST\n- Held at dispatch false",
        ),
        (
            json!([question, question, hold]),
            "- Operator question Q1\n- Held at dispatch false",
        ),
        (
            json!([{"kind":"held_at_dispatch","value":"false"}]),
            false_hold,
        ),
        (
            json!([hold]),
            "- Held at dispatch false\n\n## Background\n\n- Item demo:FIRST",
        ),
    ] {
        declarations(root, "SAMPLE", Some(entries), prose);
        assert!(!spec(root, &flags).status.success(), "{prose}");
    }
    declarations(root, "SAMPLE", None, "");
    assert!(!spec(root, &flags).status.success());
    assert!(spec(root, &flags[..2]).status.success());
}

/// Scaffold an explicit false hold and preserve a subsequent author's edits.
#[test]
fn spec_start_emits_explicit_empty_prerequisites() {
    let repo = prerequisite_fixture::repo();
    let root = repo.path();
    prerequisite_fixture::scaffold(root, "demo:SAMPLE");
    let md = root.join("docs/specs/SAMPLE.md");
    let mut authored = fs::read_to_string(&md).unwrap();
    assert!(authored.contains("## Dispatch prerequisites\n\n- Held at dispatch false\n"));
    assert!(spec(root, &["render", "demo:SAMPLE", "--strict"])
        .status
        .success());
    authored.push_str("\n## Notes\n\nAn authored note.\n");
    fs::write(&md, &authored).unwrap();
    assert!(!spec(root, &["start", "demo:SAMPLE", ".", "plan.yaml"])
        .status
        .success());
    assert_eq!(fs::read_to_string(md).unwrap(), authored);
}

/// Report pinned drift before and after the snapshot records authorized corrections.
#[test]
fn prerequisites_report_lists_spec_keeper_drift() {
    use prerequisite_fixture::{declarations, git, govern, repo, scaffold};
    use serde_json::{json, Value};
    let repo = repo();
    let root = repo.path();
    scaffold(root, "demo:SAMPLE");
    govern(root, "SAMPLE", &["demo:OLD", "demo:TWO"], &["Q1"], true);
    scaffold(root, "demo:ORPHAN");
    scaffold(root, "demo:LEGACY");
    declarations(root, "LEGACY", None, "");
    fs::write(root.join("docs/specs/PARTIAL.md"), "# PARTIAL\n").unwrap();
    git(root, &["add", "docs"]);
    git(root, &["commit", "-qm", "reviewed spec"]);
    let rev = git(root, &["rev-parse", "HEAD"]);
    govern(root, "SAMPLE", &[], &[], false);
    let mut snapshot = json!({"route":"/v1/snapshot?fmt=json","record_count":3,"snapshot":{"head_seq":40,"aliases":{"demo:OLD":"demo:OLDER","demo:OLDER":"demo:ONE"},"items":[{"key":"demo:SAMPLE","kind":"lane","state":"open","depends_on":[]},{"key":"demo:ONE","kind":"gate","state":"done","depends_on":[]},{"key":"demo:TWO","kind":"gate","state":"open","depends_on":[]}]}});
    let mut chain = vec!["demo:OLD".to_owned()];
    chain.extend((0..15).map(|number| format!("demo:ALIAS-{number}")));
    chain.push("demo:ONE".into());
    snapshot["snapshot"]["aliases"] = Value::Object(
        chain
            .windows(2)
            .map(|step| (step[0].clone(), json!(step[1])))
            .collect(),
    );
    let run = |snapshot: &Value| {
        fs::write(root.join("export.json"), snapshot.to_string()).unwrap();
        spec(
            root,
            &[
                "prerequisites-report",
                "--rev",
                &rev,
                "--snapshot",
                "export.json",
            ],
        )
    };
    let observed = |out: Output| {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(result["revision"], rev);
        result["findings"].as_array().unwrap().clone()
    };
    let findings = observed(run(&snapshot));
    let missing = |rows: Vec<Value>| {
        rows.into_iter()
            .filter(|row| row["reason"] == "missing_edge")
            .collect::<Vec<_>>()
    };
    for code in [
        "open_question",
        "held_at_dispatch",
        "orphan_packet",
        "legacy_classification_needed",
        "ambiguous_requirements",
        "incomplete_packet",
    ] {
        assert!(findings.iter().any(|row| row["reason"] == code), "{code}");
    }
    assert_eq!(
        missing(findings),
        [
            json!({"key":"demo:SAMPLE","prerequisite":"demo:ONE","state":"done","reason":"missing_edge"}),
            json!({"key":"demo:SAMPLE","prerequisite":"demo:TWO","state":"open","reason":"missing_edge"})
        ]
    );
    snapshot["snapshot"]["head_seq"] = json!(41);
    snapshot["snapshot"]["items"][0]["depends_on"] = json!(["demo:ONE", "demo:TWO"]);
    assert!(missing(observed(run(&snapshot))).is_empty());
    snapshot["record_count"] = json!(4);
    assert!(!run(&snapshot).status.success());
}
