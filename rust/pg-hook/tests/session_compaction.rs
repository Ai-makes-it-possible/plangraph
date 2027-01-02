#![cfg(unix)]

use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    /// Use only local files and the real hook binary.
    fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix("compaction fixture ")
            .tempdir()
            .unwrap();
        let guard = root.path().join("tools/hooks");
        fs::create_dir_all(&guard).unwrap();
        let installed_guard = root.path().join("installed context guard.py");
        fs::write(
            &installed_guard,
            include_bytes!("../../../tools/hooks/context_guard.py"),
        )
        .unwrap();
        std::os::unix::fs::symlink(installed_guard, guard.join("context_guard.py")).unwrap();
        let fixture = Self { root };
        fixture.policy(json!({"worker_roles": ["writer"], "compacting_roles": {"planner": {}}}));
        fixture
    }

    /// Replace the policy with this case's role configuration.
    fn policy(&self, value: Value) {
        fs::write(self.root.path().join("policy.json"), value.to_string()).unwrap();
    }

    /// Find a session's records under the isolated state root.
    fn state(&self, session: &str) -> PathBuf {
        self.root
            .path()
            .join("state/claude-hooks/session-compaction")
            .join(session)
    }

    /// Invoke the hook with no inherited role, policy, or state settings.
    fn run(&self, role: Option<&str>, event: Value) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pg-hook"));
        command
            .current_dir(self.root.path())
            .env_remove("FLEET_SESSION_NAME")
            .env("HOME", self.root.path())
            .env("XDG_STATE_HOME", self.root.path().join("state"))
            .args(["session-compaction", "--policy", "policy.json"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(role) = role {
            command.env("FLEET_SESSION_NAME", role);
        }
        let mut child = command.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(event.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        output
    }

    /// Send an event as the coordinating role and decode its optional context.
    fn context(&self, event: Value) -> String {
        let output = self.run(Some("planner"), event.clone());
        assert!(output.stderr.is_empty(), "{output:?}");
        if output.stdout.is_empty() {
            return String::new();
        }
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            value["hookSpecificOutput"]["hookEventName"],
            event["hook_event_name"]
        );
        value["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .into()
    }
}

/// Model the two registered Claude hook inputs.
fn event(session: &str, compact: bool) -> Value {
    if compact {
        json!({"session_id": session, "hook_event_name": "SessionStart", "source": "compact"})
    } else {
        json!({"session_id": session, "hook_event_name": "PostToolUse", "tool_name": "Read"})
    }
}

/// Move a timestamp back without sleeping or overriding the binary's clock.
fn backdate(path: PathBuf, seconds: u64) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    fs::write(path, (now - seconds).to_string()).unwrap();
}

/// Every compaction refreshes orders and the fifth issues the order.
#[test]
fn fifth_compaction_orders_handoff_and_each_refreshes_orders() {
    let fixture = Fixture::new();
    let orders = fixture.root.path().join("current orders");
    fixture.policy(json!({"compacting_roles": {"planner": {"orders": "current orders"}}}));
    fs::create_dir(&orders).unwrap();
    fs::write(orders.join("state.md"), "fixture contents").unwrap();
    for count in 1..=5 {
        let context = fixture.context(event("session-a", true));
        assert!(context.contains(&format!("compaction {count} of 5")));
        assert!(context.contains(&orders.display().to_string()));
        for phrase in ["newest handoff", "state.md", "your brief"] {
            assert!(context.contains(phrase));
        }
        assert!(!context.contains("fixture contents"));
        assert_eq!(context.contains("HANDOFF-NOW"), count == 5);
        assert!(fixture.context(event("session-a", false)).is_empty());
        if count == 5 {
            for phrase in [
                "compactions 5 >= 5",
                "fleet-handoff",
                "handoff-check",
                " ready <handoff-path>",
            ] {
                assert!(context.contains(phrase), "{context}");
            }
            let guard = fixture
                .root
                .path()
                .join("tools/hooks/context_guard.py")
                .canonicalize()
                .unwrap();
            assert!(context.contains(&format!(
                "python3 '{}' ready <handoff-path>",
                guard.display()
            )));
        }
    }
}

/// Age starts at the first event, and the hourly repeat has an inclusive boundary.
#[test]
fn age_and_hourly_repeat_use_persisted_timestamps() {
    let fixture = Fixture::new();
    let state = fixture.state("session-a");
    assert!(fixture.context(event("session-a", false)).is_empty());
    backdate(state.join("started"), 23 * 3600);
    let started = fs::read(state.join("started")).unwrap();
    assert!(fixture.context(event("session-a", false)).is_empty());
    assert_eq!(fs::read(state.join("started")).unwrap(), started);
    backdate(state.join("started"), 24 * 3600);
    let order = fixture.context(event("session-a", false));
    assert!(order.contains("HANDOFF-NOW") && order.contains("86400s"));
    assert!(!state.join("compactions").exists());
    assert_eq!(
        fs::metadata(&state).unwrap().permissions().mode() & 0o777,
        0o700
    );
    for name in ["started", "told", "order.lock"] {
        assert_eq!(
            fs::metadata(state.join(name)).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    backdate(state.join("told"), 59 * 60);
    assert!(fixture.context(event("session-a", false)).is_empty());
    backdate(state.join("told"), 3600);
    assert!(fixture
        .context(event("session-a", false))
        .contains("HANDOFF-NOW"));
    assert!(fixture.context(event("session-b", false)).is_empty());
    let new_session = fixture.context(event("session-b", true));
    assert!(new_session.contains("compaction 1 of 5"));
    assert!(new_session.contains(".local/share/plangraph/handoffs/planner"));
}

/// Missing or invalid global policy and excluded roles are quiet.
#[test]
fn excluded_roles_and_unusable_policy_are_silent() {
    let fixture = Fixture::new();
    for role in [None, Some("writer"), Some("other")] {
        let out = fixture.run(role, event("session-a", true));
        assert!(out.stdout.is_empty() && out.stderr.is_empty());
    }
    let policy = fixture.root.path().join("policy.json");
    for contents in [Some("{"), Some(r#"{"compacting_roles":[]}"#), None] {
        if let Some(contents) = contents {
            fs::write(&policy, contents).unwrap();
        } else {
            fs::remove_file(&policy).unwrap();
        }
        let out = fixture.run(Some("planner"), event("session-a", true));
        assert!(out.stdout.is_empty() && out.stderr.is_empty());
    }
    fs::create_dir(policy).unwrap();
    let out = fixture.run(Some("planner"), event("session-a", true));
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    assert!(!fixture.state("session-a").exists());
}

/// Reject a damaged role entry without echoing policy values.
#[test]
fn malformed_role_entry_has_one_generic_diagnostic() {
    let fixture = Fixture::new();
    for entry in [
        json!(null),
        json!({"max_compactions": 0}),
        json!({"max_age_s": -1}),
        json!({"orders": ["private value"]}),
    ] {
        fixture.policy(json!({"compacting_roles": {"planner": entry}}));
        let out = fixture.run(Some("planner"), event("session-a", true));
        assert!(out.stdout.is_empty());
        assert_eq!(
            out.stderr,
            b"pg-hook: session-compaction: invalid role policy\n"
        );
        assert!(!fixture.state("session-a").exists());
    }
}

/// Subagent and unsafe session events cannot create or increment session state.
#[test]
fn subagent_and_unsafe_session_events_are_silent() {
    let fixture = Fixture::new();
    let mut subagent = event("session-a", true);
    subagent["agent_id"] = json!(null);
    for input in [subagent, event("../outside", true)] {
        let out = fixture.run(Some("planner"), input);
        assert!(out.stdout.is_empty() && out.stderr.is_empty());
    }
    assert!(!fixture.state("session-a").exists());
    assert!(fixture
        .context(event("session-a", true))
        .contains("compaction 1 of 5"));
}

/// Concurrent first events publish a complete start time and retain all append rows.
#[test]
fn twenty_concurrent_compactions_keep_twenty_rows() {
    let fixture = Fixture::new();
    fixture.policy(json!({"compacting_roles": {"planner": {"max_compactions": 25}}}));
    let barrier = std::sync::Barrier::new(20);
    std::thread::scope(|scope| {
        let fixture = &fixture;
        let barrier = &barrier;
        let workers: Vec<_> = (0..20)
            .map(|_| {
                scope.spawn(move || {
                    barrier.wait();
                    let context = fixture.context(event("session-a", true));
                    assert!(context.contains("of 25") && !context.contains("HANDOFF-NOW"));
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
    });
    let state = fixture.state("session-a");
    assert_eq!(
        fs::metadata(state.join("compactions"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        fs::read_to_string(state.join("compactions"))
            .unwrap()
            .lines()
            .count(),
        20
    );
    assert!(fixture
        .context(event("session-a", true))
        .contains("compaction 21 of 25"));
}

/// Concurrent tool calls at the age limit emit just one order.
#[test]
fn concurrent_tool_calls_share_the_hourly_limit() {
    let fixture = Fixture::new();
    fixture.policy(json!({"compacting_roles": {"planner": {"max_age_s": 90}}}));
    assert!(fixture.context(event("session-a", false)).is_empty());
    backdate(fixture.state("session-a").join("started"), 90);
    let barrier = std::sync::Barrier::new(8);
    let orders = std::thread::scope(|scope| {
        let fixture = &fixture;
        let barrier = &barrier;
        let workers: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(move || {
                    barrier.wait();
                    fixture.context(event("session-a", false))
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .filter(|context| !context.is_empty())
            .count()
    });
    assert_eq!(orders, 1);
}

/// A file occupying the state root reliably prevents writes, even as root.
#[test]
fn unwritable_state_fails_open() {
    let fixture = Fixture::new();
    fs::write(fixture.root.path().join("state"), "").unwrap();
    let out = fixture.run(Some("planner"), event("session-a", true));
    assert!(out.stdout.is_empty());
    assert_eq!(String::from_utf8(out.stderr).unwrap().lines().count(), 1);
}
