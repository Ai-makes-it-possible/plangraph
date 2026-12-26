//! A computer is held to what its own registry entry says it serves.
use super::*;
use pg_worker_core::hosts::HostRegistry;
use serde_json::{json, Value};

/// A computer with Claude and Codex, without AGY, OpenCode and a gateway credential.
struct Computer {
    tmp: TempDir,
    daemon: Daemon,
}

impl Computer {
    /// Start one daemon on such a computer.
    fn new() -> Self {
        let tmp = TempDir::new();
        let home = tmp.path();
        let tools = home.join("tools");
        std::fs::create_dir(&tools).unwrap();
        for name in ["claude", "codex"] {
            write_script(&tools, name, "#!/bin/sh\nexit 0\n");
        }
        for name in ["adapter", "launch"] {
            write_script(&tools, name, "#!/bin/sh\n[ \"$1\" = --help ]\n");
        }
        std::fs::create_dir_all(home.join(".config/plangraph")).unwrap();
        let codex = tools.join("codex");
        let daemon = serve(daemon(home, home, codex.to_str().unwrap()), home);
        Self { tmp, daemon }
    }

    /// Replace the registry the daemon reads.
    fn registry(&self, text: &str) {
        std::fs::write(self.tmp.path().join(".config/plangraph/hosts.json"), text).unwrap();
    }

    /// Ask after writing a registry whose own entry carries `serves`, if given.
    fn ask(&self, serves: Option<Value>) -> Output {
        let mut entry = json!({"id": "here", "aliases": [], "transport": "local", "os": "linux",
            "state_dir": "/fixture/state", "session_mb": 1, "roles": [], "repos": {},
            "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1,
                     "mem_floor_mb": 1},
            "warmup": {"warmup_s": 1, "ramp_mb": {}}});
        if let Some(serves) = serves {
            entry["serves"] = serves;
        }
        let registry = json!({"version": 1, "self": "here", "hosts": [entry]}).to_string();
        HostRegistry::from_json_str(&registry).expect("fixture registry");
        self.registry(&registry);
        ready(self.tmp.path(), &self.daemon.socket)
    }
}

/// Compare the named checks of an answer.
fn assert_checks(reply: &Value, expected: [(&str, &str); 3]) {
    for (check, state) in expected {
        assert_eq!(reply["checks"][check], state, "{check}: {reply}");
    }
}

/// (a) No AGY leg and no AGY, and (c) no gateway leg and no credential: ready.
#[test]
fn spawnd_ready_lists_what_a_computer_does_not_serve_as_not_used() {
    let computer = Computer::new();
    let output = computer.ask(Some(
        json!({"harnesses": ["claude", "codex"], "gateway": false}),
    ));
    let reply = answer(&output, 0);
    assert_eq!(reply["status"], "ready");
    assert_checks(
        &reply,
        [
            ("agy", "not_used"),
            ("opencode", "not_used"),
            ("gateway", "not_used"),
        ],
    );
    assert_eq!(reply["checks"]["claude"], "ok");
    assert!(matches!(parse(&output.stdout), Some(Receipt::Ready { .. })));
}

/// (b) The same computer meant to serve AGY is unready, and only that is named.
#[test]
fn spawnd_ready_keeps_a_served_harness_that_is_missing_a_fault() {
    let computer = Computer::new();
    let serves = json!({"harnesses": ["claude", "codex", "agy"], "gateway": false});
    let output = computer.ask(Some(serves));
    let reply = answer(&output, 1);
    assert_checks(
        &reply,
        [
            ("agy", "missing"),
            ("opencode", "not_used"),
            ("gateway", "not_used"),
        ],
    );
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("unready: agy=missing\n"), "{said}");
}

/// (c) A computer meant to serve gateway legs without a credential is unready.
#[test]
fn spawnd_ready_requires_the_credential_where_gateway_legs_are_served() {
    let computer = Computer::new();
    let serves = json!({"harnesses": ["claude", "codex"], "gateway": true});
    let reply = answer(&computer.ask(Some(serves)), 1);
    assert_eq!(reply["status"], "unready");
    assert_eq!(reply["checks"]["gateway"], "no_credential", "{reply}");
}

/// (g) Without the field, and without a registry that can be read, everything is required.
#[test]
fn spawnd_ready_asks_for_everything_without_the_field() {
    let computer = Computer::new();
    let everything = [
        ("agy", "missing"),
        ("opencode", "missing"),
        ("gateway", "no_credential"),
    ];
    assert_checks(&answer(&computer.ask(None), 1), everything);
    computer.registry("{");
    let unread = ready(computer.tmp.path(), &computer.daemon.socket);
    assert_checks(&answer(&unread, 1), everything);
}
