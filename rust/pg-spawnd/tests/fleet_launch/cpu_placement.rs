use super::sandbox::{Launcher, Sandbox, LOCAL};
use serde_json::json;
use std::fs;

/// A worker session yields a RAM-rich host at the CPU limit to a less busy host.
pub(super) fn check(launcher: &Launcher) {
    if !matches!(launcher, Launcher::Rust(_)) {
        return;
    }
    let sandbox = Sandbox::new(launcher);
    sandbox.hosts(json!([
        {"name": LOCAL, "memory_floor_gib": 0, "last_resort": true},
        {"name": "roomy", "ssh": "roomy", "memory_floor_gib": 2},
        {"name": "available", "ssh": "available", "memory_floor_gib": 2},
    ]));
    fs::write(
        sandbox.path("memory-roomy"),
        "MemAvailable: 40000000 kB\npg-cpu: 8 6.4\nsome avg10=10.00\n",
    )
    .unwrap();
    fs::write(
        sandbox.path("memory-available"),
        "MemAvailable: 8000000 kB\npg-cpu: 8 2.0\nsome avg10=1.00\n",
    )
    .unwrap();
    fs::write(sandbox.path("ssh.stdout"), "forwarded dry run\n").unwrap();
    let output = sandbox.launch("writer").arg("--dry-run").output().unwrap();
    sandbox.expect(&output, 0, "forwarded dry run\n", "");
    assert_eq!(sandbox.json("ssh.json")["payload"]["host"], "available");
}
