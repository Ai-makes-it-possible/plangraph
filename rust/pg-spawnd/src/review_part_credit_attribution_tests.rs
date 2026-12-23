use super::*;
use pg_worker_core::review_finding::read_line;

/// Read the citation of one line as the reader does.
fn cited(line: &str) -> Option<pg_worker_core::review_finding::Finding> {
    match read_line(line)? {
        Reported::Cited(finding) => Some(finding),
        Reported::Uncited(_) => None,
    }
}

#[test]
fn typed_findings_share_decoration_rules_and_ignore_severity_prose() {
    for line in [
        "FINDING: HIGH src/lib.rs:8 - caller still uses the old contract",
        "  - **HIGH:** `src/lib.rs:8` caller still uses the old contract",
        "  - __HIGH:__ `src/lib.rs:8` caller still uses the old contract",
        "2. HIGH src/lib.rs:8 caller still uses the old contract",
    ] {
        let parsed = cited(line).unwrap_or_else(|| panic!("{line}"));
        assert_eq!(parsed.path, "src/lib.rs");
        assert_eq!(parsed.line, 8);
        assert_eq!(parsed.description, "caller still uses the old contract");
    }
    for line in [
        "HIGH level description without a finding",
        "HIGH: none",
        "MED: no issues",
        "- **HIGH:** none",
        "- __MED:__ no issues",
    ] {
        assert!(read_line(line).is_none(), "{line}");
    }
    // A line that only points at a place still names a severity and a line number.
    for line in [
        "HIGH priority note: see line:8 here",
        "HIGH priority note: see src/lib.rs:8 here",
    ] {
        assert!(read_line(line).is_some_and(|read| read.blocks()), "{line}");
    }
    for path in ["_build/x.rs", "a dir/lib.rs", "*literal.rs"] {
        let line = format!("FINDING: **HIGH:** {path}:8 - retains the literal path");
        assert_eq!(cited(&line).unwrap().path, path);
        let line = format!("FINDING: HIGH:{path}:8 description");
        assert_eq!(cited(&line).unwrap().path, path);
    }
    let spaced = cited("HIGH a dir/lib.rs:8 description");
    assert_eq!(spaced.unwrap().path, "a dir/lib.rs");
}

/// Demonstrate a rescued family, directory-scoped reader provenance and two item outcomes.
#[test]
fn scopes_keep_rescued_positive_and_exact_negative_independent() {
    let binding = |key: &str| Binding {
        key: key.into(),
        head: "b".repeat(40),
        epoch: 2,
        round: 3,
    };
    let manifest = ReviewManifest {
        head: "b".repeat(40),
        base: "a".repeat(40),
        criteria_digest: "fixture".into(),
        parts: [
            (Some("file-summary"), vec!["a.rs"]),
            (None, vec!["b.rs"]),
            (Some("integration"), vec!["a.rs", "reader.rs"]),
        ]
        .into_iter()
        .map(|(name, paths)| ReviewPart {
            name: name.map(str::to_owned),
            dependency_digest: String::new(),
            paths: paths.into_iter().map(str::to_owned).collect(),
            hunks: vec![],
            changed_lines: 1,
            file_count: 1,
            digest: "c".repeat(64),
        })
        .collect(),
    };
    let admission = Admission {
        unmatched: Default::default(),
        repository: "demo".into(),
        url: String::new(),
        proof_root: PathBuf::new(),
        bindings: [
            ("demo:A".into(), binding("demo:A")),
            ("demo:B".into(), binding("demo:B")),
        ]
        .into(),
        membership: [
            ("a.rs".into(), ReviewPathOwnership::Owned("demo:A".into())),
            ("b.rs".into(), ReviewPathOwnership::Owned("demo:B".into())),
        ]
        .into(),
        // Exercise reader evidence that is available only through the pinned edge.
        integration: [(
            2,
            ["reader.rs", "reader notes/caller.rs"]
                .into_iter()
                .map(|path| ReviewReaderEdge {
                    contract: "a.rs".into(),
                    symbol: "call".into(),
                    reader: Some(path.into()),
                    line: Some(19),
                })
                .collect(),
        )]
        .into(),
    };
    for (answer, verdict, expected) in [
        (
            "HIGH reader.rs:20 - wrong reader line",
            "REQUEST_CHANGES",
            vec!["demo:A"],
        ),
        (
            "HIGH b.rs:1 - outside the selected part",
            "REQUEST_CHANGES",
            vec!["demo:A", "demo:B"],
        ),
        (
            "HIGH reader notes/caller.rs:19 - incompatible reader",
            "PASS",
            vec!["demo:A"],
        ),
        (
            "HIGH reader notes/caller.rs:20 - unmatched reader line",
            "PASS",
            vec!["demo:A"],
        ),
        ("FINDING: HIGH a.rs - missing line", "PASS", vec!["demo:A"]),
    ] {
        let (findings, holds, _) = attribution(&admission, 2, &manifest, answer, &json!(verdict));
        assert!(findings.is_empty(), "{answer}");
        assert_eq!(
            holds,
            expected.into_iter().map(str::to_owned).collect(),
            "{answer}"
        );
    }
    // A finding outside its part is never dropped: it holds the item of the part that reported it.
    let (findings, holds, passed) = attribution(
        &admission,
        1,
        &manifest,
        "HIGH reader notes/caller.rs:19 - reader from another part",
        &json!("PASS"),
    );
    assert!(findings.is_empty() && !passed);
    assert_eq!(holds, ["demo:B".to_owned()].into());
    let (findings, holds, _) = attribution(
        &admission,
        2,
        &manifest,
        "HIGH: none\nMED: no issues\n- **HIGH:** none",
        &json!("PASS"),
    );
    assert!(findings.is_empty() && holds.is_empty());
    let (findings, holds, passed) = attribution(
        &admission,
        2,
        &manifest,
        "HIGH priority note: see line:8 here",
        &json!("PASS"),
    );
    assert!(findings.is_empty() && !holds.is_empty() && !passed);
    let mut votes: Vec<_> = [
        (0, "anthropic", "PASS", ""),
        (0, "muse", "PASS", ""),
        (1, "anthropic", "PASS", ""),
        (1, "deepseek", "PASS", ""),
        (
            2,
            "muse",
            "REQUEST_CHANGES",
            "FINDING: HIGH reader.rs:19 - incompatible reader",
        ),
        (2, "anthropic", "PASS", ""),
    ]
    .into_iter()
    .enumerate()
    .map(|(n, (index, family, verdict, answer))| {
        let (findings, holds, pass) =
            attribution(&admission, index, &manifest, answer, &json!(verdict));
        Vote {
            pass,
            outcome: json!({"verdict":verdict}),
            findings,
            holds,
            family: family.into(),
            index,
            run: format!("run-fixture{n}"),
            attempt: 1,
            record_digest: "e".repeat(64),
            delivery_digest: "f".repeat(64),
        }
    })
    .collect();
    let (requests, holds) = requests_for(
        &admission,
        &manifest,
        &votes,
        (2, false),
        "manifest",
        "membership",
        "roster",
    )
    .unwrap();
    assert!(holds.is_empty(), "{holds:?}");
    assert_eq!(requests[0]["key"], "demo:A");
    // A block names only the families that block, so a later pass cannot change it.
    assert_eq!(requests[0]["families"].as_array().unwrap().len(), 1);
    assert_eq!(requests[0]["families"][0]["verdict"], "REQUEST_CHANGES");
    assert_eq!(requests[1]["key"], "demo:B");
    assert_eq!(requests[1]["families"][1]["family"], "deepseek");
    assert!(requests[1]["families"]
        .as_array()
        .unwrap()
        .iter()
        .all(|family| family["verdict"] == "PASS"));
    let large = Finding {
        severity: "HIGH".into(),
        path: "a.rs".into(),
        line: 1,
        description: "x".repeat(pg_worker_core::review_split::MAX_PART_FINDING_DESCRIPTION + 1),
        end: 1,
        also: Vec::new(),
    };
    let key = BTreeSet::from(["demo:A".into()]);
    votes[4].findings = vec![(large.clone(), key.clone())];
    let (requests, holds) = requests_for(
        &admission,
        &manifest,
        &votes,
        (2, false),
        "manifest",
        "membership",
        "roster",
    )
    .unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["key"], "demo:B");
    assert_eq!(holds["demo:A"], "item_findings_exceed_wire_limits");

    let limit = pg_worker_core::review_split::MAX_PART_FINDINGS;
    let normal = Finding {
        description: "bounded".into(),
        ..large
    };
    votes[4].findings = vec![(normal.clone(), key.clone()); limit];
    votes[1].findings = vec![(normal.clone(), key.clone())];
    let (requests, holds) = requests_for(
        &admission,
        &manifest,
        &votes,
        (2, false),
        "manifest",
        "membership",
        "roster",
    )
    .unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(holds["demo:A"], "item_findings_exceed_wire_limits");

    votes[4].findings.clear();
    votes[1].findings.clear();
    votes[2].findings = vec![(normal, key)];
    let (requests, holds) = requests_for(
        &admission,
        &manifest,
        &votes,
        (2, false),
        "manifest",
        "membership",
        "roster",
    )
    .unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["key"], "demo:B");
    assert_eq!(holds["demo:A"], "ownership_or_dissent_unresolved");
}

/// Publish one integration-bound item from the given family votes: index, family, answer.
fn single_item(
    rule: (usize, bool),
    rows: &[(usize, &str, &str)],
) -> (Vec<Value>, Vec<&'static str>) {
    let manifest = ReviewManifest {
        head: "b".repeat(40),
        base: "a".repeat(40),
        criteria_digest: "fixture".into(),
        parts: [None, Some("integration")]
            .into_iter()
            .map(|name| ReviewPart {
                name: name.map(str::to_owned),
                dependency_digest: String::new(),
                paths: vec!["a.rs".into()],
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: "c".repeat(64),
            })
            .collect(),
    };
    let admission = Admission {
        unmatched: Default::default(),
        repository: "demo".into(),
        url: String::new(),
        proof_root: PathBuf::new(),
        bindings: [(
            "demo:A".into(),
            Binding {
                key: "demo:A".into(),
                head: "b".repeat(40),
                epoch: 2,
                round: 3,
            },
        )]
        .into(),
        membership: [("a.rs".into(), ReviewPathOwnership::Owned("demo:A".into()))].into(),
        integration: Default::default(),
    };
    let votes: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(n, (index, family, answer))| {
            let verdict = json!(if answer.is_empty() {
                "PASS"
            } else {
                "REQUEST_CHANGES"
            });
            let (findings, holds, pass) =
                attribution(&admission, *index, &manifest, answer, &verdict);
            Vote {
                pass,
                outcome: json!({"verdict":verdict}),
                findings,
                holds,
                family: (*family).into(),
                index: *index,
                run: format!("run-fixture{n}"),
                attempt: 1,
                record_digest: "e".repeat(64),
                delivery_digest: "f".repeat(64),
            }
        })
        .collect();
    let (requests, holds) = requests_for(
        &admission,
        &manifest,
        &votes,
        rule,
        "manifest",
        "membership",
        "roster",
    )
    .unwrap();
    (requests, holds.into_values().collect())
}

/// The recorded seat count changes only how many passing families a scope needs.
#[test]
fn recorded_seat_count_keeps_dissent_and_missing_scopes_held() {
    let one = [(0, "muse", ""), (1, "muse", "")];
    let (single, pair) = ((1, false), (2, false));
    assert_eq!(
        single_item(single, &one).0[0]["families"][0]["verdict"],
        "PASS"
    );
    assert_eq!(single_item(pair, &one).1, ["insufficient_item_coverage"]);
    assert_eq!(
        single_item(single, &one[..1]).1,
        ["insufficient_item_coverage"],
        "a scope without a passing vote"
    );
    for severity in ["HIGH", "MED"] {
        let finding = format!("FINDING: {severity} a.rs:1 - dissent");
        // A block is published even while another seat can still vote.
        for rule in [single, (1, true)] {
            let (requests, _) = single_item(rule, &[(0, "muse", &finding), (1, "muse", "")]);
            let verdict = &requests[0]["families"][0]["verdict"];
            assert_eq!(verdict, "REQUEST_CHANGES", "{severity} {rule:?}");
        }
    }
    // A block names its blocking families only, so a spare that passes later changes nothing.
    let one_blocks = [
        (0, "muse", "FINDING: HIGH a.rs:1 - dissent"),
        (1, "muse", ""),
    ];
    let mut later = one_blocks.to_vec();
    later.extend([(0, "deepseek", ""), (1, "deepseek", "")]);
    assert_eq!(
        single_item(single, &one_blocks).0,
        single_item(single, &later).0
    );
    // The family minimum counts for a PASS only: one family's block goes out.
    let dissent = [(0, "muse", "FINDING: HIGH a.rs:1 - dissent")];
    let (requests, _) = single_item(pair, &dissent);
    assert_eq!(requests[0]["families"][0]["verdict"], "REQUEST_CHANGES");
    let booked_pair = [
        (0, "muse", ""),
        (1, "muse", ""),
        (0, "deepseek", ""),
        (1, "deepseek", ""),
    ];
    assert_eq!(
        single_item(single, &booked_pair),
        single_item(pair, &booked_pair)
    );
    let families = &single_item(single, &booked_pair).0[0]["families"];
    assert_eq!(families.as_array().unwrap().len(), 2);
    for required in [1, 2] {
        let held = single_item((required, true), &booked_pair).1;
        assert_eq!(held, ["review_pending"], "{required}");
    }
}
