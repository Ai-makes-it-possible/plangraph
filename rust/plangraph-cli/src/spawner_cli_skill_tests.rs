use std::{fs, path::Path};

/// Keep documented run commands usable when the project spawner MCP server is disabled.
#[test]
fn project_skills_use_the_spawner_cli() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |path: &str| fs::read_to_string(root.join(path)).unwrap();
    assert!(!read(".mcp.json").contains("\"plangraph-spawner\""));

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
