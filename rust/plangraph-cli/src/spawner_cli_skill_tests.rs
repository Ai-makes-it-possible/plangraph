use std::{fs, path::Path};

/// Keep documented run commands usable when the project spawner MCP server is disabled.
#[test]
fn project_skills_use_the_spawner_cli() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |path: &str| fs::read_to_string(root.join(path)).unwrap();
    let source = read(".mcp.json");
    let config: serde_json::Value = serde_json::from_str(&source).unwrap();
    let servers = config["mcpServers"].as_object().unwrap();
    assert_eq!(
        servers.keys().map(String::as_str).collect::<Vec<_>>(),
        ["omnigraph"]
    );

    let token = regex::Regex::new(r"[A-Za-z0-9+/_-]{32,}").unwrap();
    assert!(!source.to_ascii_lowercase().contains("bearer"));
    assert!(!token.is_match(&source));
    assert_eq!(
        servers["omnigraph"]["env"]["OMNIGRAPH_TOKEN"],
        "${OMNIGRAPH_TOKEN}"
    );

    let fragment = read("changelog.d/MCP-SPAWNER-PROJECT-SERVER.md");
    assert_eq!(fragment.lines().count(), 1);
    assert!(fragment.starts_with("- "));
    let port = regex::Regex::new(r#"://[^\s"]+:\d+"#).unwrap();
    assert!(!port.is_match(&source));
    assert!(!port.is_match(&fragment));

    let mut paths = vec![root.join("skills")];
    while let Some(path) = paths.pop() {
        if path.is_dir() {
            paths.extend(
                std::fs::read_dir(path)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
        } else if matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("md" | "json")
        ) {
            let contents = std::fs::read_to_string(&path).unwrap();
            assert!(!contents.contains("plangraph_agent_"), "{}", path.display());
            assert!(
                !contents.contains("plangraph_session_"),
                "{}",
                path.display()
            );
        }
    }
    for command in ["spawn", "status", "result", "wait"] {
        let invocation = format!("tools/plangraph-spawn {command}");
        for skill in ["plangraph-spawn", "attended-implementer"] {
            assert!(
                read(&format!("skills/{skill}/SKILL.md")).contains(&invocation),
                "{skill} must document {invocation}"
            );
        }
    }
}

/// Keep the writer and landing workflows attached to the shared test-selection rule.
#[test]
fn writer_and_landing_skills_link_to_test_coverage() {
    let skills = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
    let entry = "test-coverage/SKILL.md";
    let workflows = [
        ("batch-writer/SKILL.md", ".."),
        ("implement/SKILL.md", ".."),
        ("attended-implementer/SKILL.md", ".."),
        (
            "attended-implementer/references/operating-model.md",
            "../..",
        ),
    ];
    let missing: Vec<_> = workflows
        .into_iter()
        .filter_map(|(path, parent)| {
            let source = fs::read_to_string(skills.join(path)).unwrap();
            let link = format!("]({parent}/{entry})");
            (!source.contains(&link)).then_some(path)
        })
        .collect();
    assert!(
        missing.is_empty(),
        "missing test-coverage links: {missing:?}"
    );
}
