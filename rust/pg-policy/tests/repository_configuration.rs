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

/// Keep the base failure trailer exception in the sole copy of the procedure.
#[test]
fn batch_writer_documents_base_failure_trailers_once() {
    let procedures = include_str!("../../../skills/batch-writer/references/procedures.md");
    assert_eq!(procedures.matches("`Fails-at-Base:").count(), 1);
    assert!(procedures.contains("unless the Run values say otherwise"));
}
