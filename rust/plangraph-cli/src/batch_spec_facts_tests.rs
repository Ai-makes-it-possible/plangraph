use super::*;

/// Build the brief through the same design reference path as a batch writer.
fn design_brief(root: &Path, key: &str, reference: &str) -> Result<String, String> {
    let input: Input = serde_json::from_value(serde_json::json!({
        "writer": {},
        "items": [{"key": format!("plangraph:{key}"), "kind": "lane",
                   "text": "How: use the spec", "design_ref": reference}],
        "design_roots": {"plangraph": root}
    }))
    .unwrap();
    brief(&input, &plan(&input))
}

#[test]
fn batch_spec_facts_render_for_all_five_migrated_specs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // Each digest binds the original prose facts in their packet order.
    let original_facts = BTreeMap::from([
        (
            "FIX-ROUND-RESUME-THROUGH-SPAWNER",
            "6486eb01c6ca22626fe0b46635a6215c3288902dc8abadfb4cc15c42bbe1705f",
        ),
        (
            "FLOW-SNAPSHOT-COLLECTOR",
            "a70052121100570413dd12a10866f1a3664389767920f4878bf0527365488ab8",
        ),
        (
            "LE-ATTEMPT-ROWS-MISSING-ON-MOST-SPAWN-PATHS",
            "ecfd44269e95721c7c6eea9aba2253598e55848f06f34345471102549c31af4e",
        ),
        (
            "LE-CI-FLAKE-ENTRY-REPLAY",
            "1f9618d52455657c973fd18c26b07f2344d7f511fe36218b47581385fc2d5276",
        ),
        (
            "LE-WRITER-RESPAWN-STARTS-FRESH-SESSION",
            "f3b06d504143bbc843cfc52ad94fb6fa7e12a855265d8ff1dc5bcd9218d574e6",
        ),
    ]);
    let fixtures: &[(&str, &[&str])] = &[
        ("FIX-ROUND-RESUME-THROUGH-SPAWNER", &[
            "No broader write authority", "b153/b183 retain their existing ownership.",
            "cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test native_resume_route",
        ]),
        ("FLOW-SNAPSHOT-COLLECTOR", &[
            "No host install", "Confirm how the collector must report operator-order evidence",
            "cargo test --manifest-path rust/Cargo.toml -p pg-worker-core --test flow_collect",
        ]),
        ("LE-ATTEMPT-ROWS-MISSING-ON-MOST-SPAWN-PATHS", &[
            "No new transport, producer, live activation or b181 test ownership",
            "Keep log evidence for actual run/row coverage", "D-6661",
        ]),
        ("LE-CI-FLAKE-ENTRY-REPLAY", &[
            "No workflow or gate edits without the exact route grant",
            "Confirm which active landing entry point consumes the true-part replay evidence.",
            "python3 -m pytest -q tests/test_ci_select_entry.py tests/test_merge_batch_part_entry.py tests/test_merge_batch_build.py",
        ]),
        ("LE-WRITER-RESPAWN-STARTS-FRESH-SESSION", &[
            "No launcher cutover, real session restart", "existing Rust launcher cutovers",
            "cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test fleet_launch_parity",
        ]),
    ];
    for (key, facts) in fixtures {
        let brief = design_brief(&root, key, &format!("docs/specs/{key}.md")).unwrap();
        let (prose, packet) = brief.split_once("## Scope exclusions").expect(key);
        for fact in *facts {
            assert!(packet.contains(fact), "{key} lost {fact}");
        }
        let rendered_facts = packet
            .lines()
            .take_while(|line| !line.starts_with("```"))
            .filter_map(|line| line.strip_prefix("- "))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            crate::runner::download::sha256_bytes(format!("{rendered_facts}\n").as_bytes()),
            original_facts[key],
            "{key} changed a migrated fact"
        );
        assert!(
            !prose.contains("\n- Scope."),
            "{key} still uses prose Scope"
        );
        assert!(
            !prose.contains("\n- Checks."),
            "{key} still uses prose Checks"
        );
    }
}

#[test]
fn batch_spec_facts_refuses_prose_scope_without_typed_fields() {
    let root = tempfile::tempdir().unwrap();
    let specs = root.path().join("docs/specs");
    std::fs::create_dir_all(&specs).unwrap();
    std::fs::write(
        specs.join("DEMO.md"),
        "# DEMO\n\n- spec format. typed-facts\n\n## Scope\n\nKeep production idle.\n",
    )
    .unwrap();
    std::fs::write(specs.join("DEMO.card.yaml"), "project: plangraph\n").unwrap();

    let error = design_brief(root.path(), "DEMO", "docs/specs/DEMO.md").unwrap_err();
    assert!(error.contains("plangraph:DEMO"), "{error}");
    assert!(error.contains("Scope"), "{error}");
}
