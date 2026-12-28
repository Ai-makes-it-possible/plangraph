use super::{json, Computer};

/// A running Claude process keeps its job when the session registry has no usable entry.
#[test]
fn rosterless_claude_jobs_match_session_arguments_without_a_registry_entry() {
    let id = "01234567-1234-4321-abcd-0123456789ab";
    let inline = format!("--resume={id}");
    for (argv, corrupt) in [
        (&["claude", "--resume", id][..], false),
        (&["claude", "--session-id", id][..], true),
        (&["node", "claude.js", &inline][..], false),
    ] {
        let computer = Computer::new();
        computer.put(
            "home/.claude/jobs/example/state.json",
            json!({"sessionId":id,"state":"blocked","name":"queued work"}),
        );
        if corrupt {
            computer.put("home/.claude/sessions/51.json", "unreadable as JSON");
        }
        computer.process(51, 1, 100, argv, "home/trees/build");
        let rows = computer.rows();
        assert_eq!(rows.len(), 1, "{argv:?}");
        assert_eq!(rows[0]["name"], "queued work", "{argv:?}");
        assert_eq!(rows[0]["state"], "blocked", "{argv:?}");
        assert_eq!(rows[0]["wait"], "owner", "{argv:?}");
    }
}
