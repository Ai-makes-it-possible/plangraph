use serde_json::Value;

/// Claude's enabled MCP servers must be defined in its repository config.
#[test]
fn enabled_mcp_servers_have_definitions() {
    let settings: Value =
        serde_json::from_str(include_str!("../../../.claude/settings.json")).unwrap();
    let config: Value = serde_json::from_str(include_str!("../../../.mcp.json")).unwrap();
    let definitions = config["mcpServers"].as_object().unwrap();
    for server in settings["enabledMcpjsonServers"].as_array().unwrap() {
        let name = server.as_str().unwrap();
        assert!(definitions.contains_key(name), "missing MCP server {name}");
    }
}

/// Every file below a directory; an unreadable entry fails the caller.
fn files(directory: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            found.extend(files(&entry.path()));
        } else {
            found.push(entry.path());
        }
    }
    found
}

/// No skill and no project MCP file sends an agent to an MCP spawner tool.
#[test]
fn spawner_cli_only_skills_name_no_mcp_spawner_tool() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scanned = files(&root.join("skills"));
    assert!(scanned.len() > 20, "the skill tree was not read");
    let tools = ["plangraph_agent_", "plangraph_session_"];
    let servers = ["plangraph-spawner", "spawner MCP"];
    let mut named = Vec::new();
    for file in scanned {
        let bytes = std::fs::read(&file).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        for name in tools.iter().chain(&servers) {
            if text.contains(name) {
                named.push(format!("{}: {name}", file.display()));
            }
        }
    }
    let config = include_str!("../../../.mcp.json");
    named.extend(
        tools
            .iter()
            .filter(|name| config.contains(**name))
            .map(|n| n.to_string()),
    );
    assert!(named.is_empty(), "{named:#?}");
}

/// The two entry skills give the commands that start a run and read it.
#[test]
fn spawner_cli_only_skills_name_the_commands() {
    let spawn = include_str!("../../../skills/plangraph-spawn/SKILL.md");
    let attended = include_str!("../../../skills/attended-implementer/SKILL.md");
    for skill in [spawn, attended] {
        for verb in ["spawn", "status", "result", "wait"] {
            let command = format!("plangraph-spawn {verb}");
            assert!(skill.contains(&command), "no `{command}`");
        }
    }
    assert!(spawn.contains("plangraph-spawn route"));
}

/// Keep the base failure trailer exception in the sole copy of the procedure.
#[test]
fn batch_writer_documents_base_failure_trailers_once() {
    let procedures = include_str!("../../../skills/batch-writer/references/procedures.md");
    assert_eq!(procedures.matches("`Fails-at-Base:").count(), 1);
    assert!(procedures.contains("unless the Run values say otherwise"));
}

/// Every inventory row must have a Rust implementation and a Rust test on this tranche.
#[test]
fn fix2_repository_python_ports_inventory_names_existing_counterparts() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for row in include_str!("../python-port-inventory.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        let fields: Vec<_> = row.split('\t').collect();
        for file in [fields[1], fields[3]] {
            assert!(
                root.join(file).is_file(),
                "missing Rust counterpart: {file}"
            );
        }
    }
}
