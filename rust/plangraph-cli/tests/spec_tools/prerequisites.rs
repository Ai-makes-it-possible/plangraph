/// Require an explicit readiness refusal, including its diagnostic.
fn spec_refusal(output: Output, expected: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && stderr.contains(expected),
        "{stderr}"
    );
}

/// Refuse disagreement, invalid entries, and declarations hidden by false fence openers.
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
    let authored = fs::read_to_string(&path).unwrap();
    assert!(authored.contains("\r\n- Item demo:FIRST\r\n"));
    assert!(spec(root, &flags).status.success());
    let background = "\r\n## Background\r\n\r\n- Item demo:EXAMPLE is a background example.\r\n";
    fs::write(&path, format!("{authored}{background}")).unwrap();
    assert!(spec(root, &flags).status.success());
    for marker in ["```code```", "    ```", "\t~~~"] {
        fs::write(
            &path,
            format!("{authored}{background}{marker}\r\n- Item demo:OUTSIDE\r\n"),
        )
        .unwrap();
        spec_refusal(
            spec(root, &flags),
            "declaration outside its Markdown section",
        );
    }
    fs::write(
        &path,
        format!("{authored}{background} ```text\r\n- Item demo:OUTSIDE\r\n ```\r\n"),
    )
    .unwrap();
    assert!(spec(root, &flags).status.success());
    spec_refusal(
        spec(root, &["render", "demo:SAMPLE", "--strict", "--strict"]),
        "duplicate spec render option --strict",
    );

    let hold = json!({"kind":"held_at_dispatch","value":false});
    let dep = json!({"kind":"item","key":"demo:FIRST"});
    let question = json!({"kind":"operator_question","id":"Q1"});
    let false_hold = "- Held at dispatch false";
    let mismatch = "Markdown and card declarations differ";
    let missing = "require both the Markdown section and card list";
    for (entries, prose, diagnostic) in [
        (Some(json!([hold])), "- Held at dispatch true", mismatch),
        (
            Some(json!([hold])),
            "- Item demo:FIRST\n- Held at dispatch false",
            mismatch,
        ),
        (Some(json!([dep, hold])), false_hold, mismatch),
        (
            Some(json!([dep, dep, hold])),
            "- Item demo:FIRST\n- Held at dispatch false",
            "duplicate item key",
        ),
        (
            Some(json!([question, question, hold])),
            "- Operator question Q1\n- Held at dispatch false",
            "duplicate question ID",
        ),
        (
            Some(json!([{"kind":"held_at_dispatch","value":"false"}])),
            false_hold,
            "invalid value type",
        ),
        (
            Some(json!([hold])),
            "- Held at dispatch false\n\n## Background\n\n- Item demo:FIRST",
            "declaration outside its Markdown section",
        ),
        (Some(json!([hold])), "", missing),
        (None, false_hold, missing),
    ] {
        declarations(root, "SAMPLE", entries, prose);
        spec_refusal(spec(root, &flags), diagnostic);
    }
    declarations(root, "SAMPLE", None, "");
    spec_refusal(spec(root, &flags), "legacy packet requires classification");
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
    spec_refusal(
        spec(root, &["start", "demo:SAMPLE", ".", "plan.yaml"]),
        "already holds a different revision",
    );
    assert_eq!(fs::read_to_string(md).unwrap(), authored);
}

/// Report exact ordered drift against the pinned revision and reject incomplete exports.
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
    scaffold(root, "demo:DOT.TED");
    scaffold(root, "demo:BROKEN");
    fs::remove_file(root.join("docs/specs/BROKEN.tree.tsv")).unwrap();
    fs::write(root.join("docs/specs/PARTIAL.md"), "# PARTIAL\n").unwrap();
    fs::write(root.join("docs/specs/odd filename.md"), "# Unrelated\n").unwrap();
    git(root, &["add", "docs"]);
    git(root, &["commit", "-qm", "reviewed spec"]);
    let rev = git(root, &["rev-parse", "HEAD"]);
    govern(root, "SAMPLE", &[], &[], false);

    let row = |key, kind, state, link| json!({"key":key,"kind":kind,"state":state,"depends_on":[],"design_ref":link});
    let rows = [
        row("demo:SAMPLE", "lane", "open", Some("docs/specs/ORPHAN.md")),
        row("demo:ONE", "gate", "done", None),
        row("demo:TWO", "gate", "cancelled", None),
        row("demo:DOT.TED", "lane", "open", Some("")),
        row("demo:BROKEN", "lane", "open", None),
        row("demo:UNMATCHED", "lane", "open", None),
        row("demo:LEGACY", "lane", "open", None),
    ];
    let mut chain = vec!["demo:OLD".to_owned()];
    chain.extend((0..15).map(|number| format!("demo:ALIAS-{number}")));
    chain.push("demo:ONE".into());
    let aliases = Value::Object(
        chain
            .windows(2)
            .map(|step| (step[0].clone(), json!(step[1])))
            .collect(),
    );
    let mut snapshot = json!({"route":"/v1/snapshot?fmt=json","record_count":rows.len(),"snapshot":{"head_seq":40,"aliases":aliases,"items":rows}});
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
    let observed = |snapshot: &Value, active_legacy| {
        let out = run(snapshot);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(result["revision"], rev);
        assert_eq!(result["head_seq"], snapshot["snapshot"]["head_seq"]);
        assert_eq!(result["record_count"], rows.len());
        assert_eq!(result["legacy_review_required"], 1);
        assert_eq!(result["active_legacy_lanes"], active_legacy);
        result["findings"].as_array().unwrap().clone()
    };
    let expected = vec![
        json!({"path":"docs/specs/BROKEN.md","reason":"incomplete_packet"}),
        json!({"key":"demo:LEGACY","path":"docs/specs/LEGACY.md","reason":"legacy_classification_needed"}),
        json!({"key":"demo:LEGACY","path":"docs/specs/LEGACY.md","reason":"ambiguous_requirements","detail":"Review legacy dispatch prose and confirm unresolved predecessor or approval requirements."}),
        json!({"key":"demo:ORPHAN","path":"docs/specs/ORPHAN.md","reason":"orphan_packet"}),
        json!({"path":"docs/specs/PARTIAL.md","reason":"incomplete_packet"}),
        json!({"key":"demo:SAMPLE","path":"docs/specs/SAMPLE.md","reason":"unverified_packet"}),
        json!({"key":"demo:SAMPLE","prerequisite":"demo:ONE","state":"done","reason":"missing_edge"}),
        json!({"key":"demo:SAMPLE","prerequisite":"demo:TWO","state":"cancelled","reason":"missing_edge"}),
        json!({"key":"demo:SAMPLE","prerequisite":"demo:TWO","state":"cancelled","reason":"invalid_prerequisite"}),
        json!({"key":"demo:SAMPLE","id":"Q1","reason":"open_question"}),
        json!({"key":"demo:SAMPLE","reason":"held_at_dispatch"}),
        json!({"key":"demo:UNMATCHED","state":"open","reason":"lane_without_packet"}),
    ];
    assert_eq!(observed(&snapshot, 1), expected);
    assert_eq!(observed(&snapshot, 1), expected);
    let mut shared_link = snapshot.clone();
    shared_link["snapshot"]["items"][0]["design_ref"] = json!("docs/design.md");
    let without_mismatch: Vec<_> = expected
        .iter()
        .filter(|finding| finding["reason"] != "unverified_packet")
        .cloned()
        .collect();
    assert_eq!(observed(&shared_link, 1), without_mismatch);
    snapshot["snapshot"]["head_seq"] = json!(41);
    snapshot["snapshot"]["items"][0]["depends_on"] = json!(["demo:ONE", "demo:TWO"]);
    let corrected: Vec<_> = expected
        .into_iter()
        .filter(|finding| finding["reason"] != "missing_edge")
        .collect();
    snapshot["snapshot"]["items"][rows.len() - 1]["state"] = json!("done");
    assert_eq!(observed(&snapshot, 0), corrected);

    for (field, value) in [
        ("route", json!("/v1/snapshot?project=demo")),
        ("record_count", json!(1)),
    ] {
        let mut invalid = snapshot.clone();
        invalid[field] = value;
        spec_refusal(run(&invalid), "lacks unfiltered snapshot coverage");
    }
    let mut filtered = snapshot.clone();
    filtered["snapshot"]["filter"] = json!({"project":"demo"});
    spec_refusal(run(&filtered), "lacks unfiltered snapshot coverage");
    let mut too_long = snapshot.clone();
    too_long["snapshot"]["aliases"]["demo:PREV"] = json!("demo:OLD");
    spec_refusal(run(&too_long), "alias chain exceeds the resolution limit");
    let mut cyclic = snapshot.clone();
    cyclic["snapshot"]["aliases"]["demo:ONE"] = json!("demo:OLD");
    spec_refusal(run(&cyclic), "alias chain exceeds the resolution limit");
    snapshot["snapshot"]["aliases"]["demo:LOST"] = json!("demo:ABSENT");
    spec_refusal(run(&snapshot), "invalid Keeper snapshot alias");
}

/// A masked or malformed Keeper row is one finding; the report still lists the rest.
#[test]
fn prerequisites_report_names_a_bad_keeper_row_and_still_reports() {
    use prerequisite_fixture::{git, repo, scaffold};
    use serde_json::{json, Value};
    let repo = repo();
    let root = repo.path();
    scaffold(root, "demo:SAMPLE");
    git(root, &["add", "docs"]);
    git(root, &["commit", "-qm", "reviewed spec"]);
    let rev = git(root, &["rev-parse", "HEAD"]);
    let row = |key: &str, state: &str, deps: Value| {
        json!({"key":key,"kind":"lane","state":state,"depends_on":deps,"design_ref":null})
    };
    let rows = [
        row("demo:SAMPLE", "open", json!([])),
        row("demo:[REDACTED]", "cancelled", json!([])),
        row("demo:ODD-STATE", "odd", json!([])),
        row("demo:DEP", "open", json!(["demo:[MASKED]"])),
    ];
    let run = |rows: &[Value]| {
        let snapshot = json!({"route":"/v1/snapshot?fmt=json","record_count":rows.len(),
            "snapshot":{"head_seq":40,"aliases":{},"items":rows}});
        fs::write(root.join("export.json"), snapshot.to_string()).unwrap();
        spec(
            root,
            &["prerequisites-report", "--rev", &rev, "--snapshot", "export.json"],
        )
    };
    let out = run(&rows);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    let bad: Vec<_> = result["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|finding| finding["reason"] == "invalid_keeper_row")
        .map(|finding| {
            finding["key"]
                .as_str()
                .map_or_else(|| format!("row {}", finding["row"]), str::to_owned)
        })
        .collect();
    // A masked key is named by its row only; valid keys are named in full.
    assert_eq!(bad, ["row 2", "demo:ODD-STATE", "demo:DEP"]);
    assert!(!result.to_string().contains("REDACTED"));
    assert!(result["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|finding| finding["key"] == "demo:DEP" && finding["reason"] == "lane_without_packet"));
    let twice = [rows[0].clone(), rows[0].clone()];
    spec_refusal(run(&twice), "duplicate Keeper snapshot row");
}
