use super::{placement, Launcher, Sandbox, DRY, LOCAL, REMOTE};
use serde_json::json;
use std::fs;

/// Keep the previous preview wire exact and assert the added host-bound readiness.
pub(super) fn expected_preview_wire(sandbox: &Sandbox, prior: &str) -> String {
    let readiness: pg_worker_core::admission::Capabilities =
        serde_json::from_value(sandbox.json(&format!("xdg/plangraph/host-ready/{REMOTE}.json")))
            .unwrap();
    let readiness = serde_json::to_string(&readiness).unwrap();
    let evidence = format!(r#"{{"host":"{REMOTE}","run_id":null,"readiness":{readiness}}}"#);
    let argument = serde_json::to_string(&evidence).unwrap();
    prior.replacen(
        r#"], "spec""#,
        &format!(r#", "--forwarded-placement", {argument}], "spec""#),
        1,
    )
}

pub(super) fn check_local_memory(launcher: &Launcher) {
    let s = Sandbox::new(launcher);
    s.hosts(json!([
        {"name":LOCAL, "memory_source":"windows", "memory_floor_gib":0.5},
        {"name":REMOTE, "ssh":"fixture-hop", "memory_floor_gib":0},
        {"name":"fixture-disabled", "enabled":false, "last_resort":true, "memory_floor_gib":0},
    ]));
    fs::write(s.path("windows-kb"), "0\n").unwrap();
    fs::write(s.path("memory-fixture-hop"), "MemAvailable: 1024 kB\n").unwrap();
    fs::write(s.path("ssh.stdout"), DRY).unwrap();
    let out = s.launch("writer").arg("--dry-run").output().unwrap();
    s.expect(
        &out,
        0,
        DRY,
        if matches!(launcher, Launcher::Rust(_)) {
            "skip fixture-local: mem 0 MiB < need 513 MiB\n"
        } else {
            "skip fixture-local: MemAvailable 0 MB < floor 512 MB\n"
        },
    );
    assert!(s.path("interop").exists());
    fs::remove_file(s.path("interop")).unwrap();

    s.hosts(json!([{"name":LOCAL, "memory_source":"windows", "memory_floor_gib":0}]));
    fs::write(s.path("windows-kb"), "1048576\n").unwrap();
    let out = s
        .launch("review")
        .arg("--dry-run")
        .env("FLEET_MEMINFO", s.path("unreadable-meminfo"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", s.normalize(&out.stderr));
    assert!(s.normalize(&out.stdout).starts_with("cd $ROOT/work && "));
    assert_eq!(
        s.path("interop").exists(),
        matches!(launcher, Launcher::Rust(_))
    );
    s.no_launch();
    if matches!(launcher, Launcher::Rust(_)) {
        let refused = s.launch_at("review", "missing-work").output().unwrap();
        assert_eq!(refused.status.code(), Some(2));
        assert!(
            s.normalize(&refused.stderr).contains("is not a directory"),
            "{refused:?}"
        );
        assert!(!s.path("xdg/plangraph/admission-ledger.json").exists());
        assert!(!s.path("child.json").exists());
    }
}

pub(super) fn check_selection_errors(launcher: &Launcher) {
    let s = Sandbox::new(launcher);
    s.hosts(json!([
        {"name":"fixture-no-floor"},
        {"name":"fixture-invalid", "memory_floor_gib":-1},
        {"name":REMOTE, "ssh":"fixture-hop", "memory_floor_gib":1},
    ]));
    fs::write(s.path("memory-fixture-hop"), "invalid\n").unwrap();
    let out = s.launch("review").arg("--dry-run").output().unwrap();
    s.expect(
        &out,
        2,
        "",
        &format!(
            concat!(
                "skip fixture-no-floor: no memory floor\n",
                "skip fixture-invalid: invalid memory floor\n",
                "{}"
            ),
            if matches!(launcher, Launcher::Rust(_)) {
                concat!(
                    "skip fixture-remote: unknown: host unreachable\n",
                    "fleet-launch: placement_unavailable: queue: no host admits (no queue)\n",
                )
            } else {
                concat!(
                    "skip fixture-remote: memory unknown\n",
                    "fleet-launch: no host above memory floor (no queue)\n",
                )
            }
        ),
    );
    s.no_launch();

    placement(&s);
    let out = s.launch("routing").arg("--dry-run").output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", s.normalize(&out.stderr));
    assert!(s.normalize(&out.stdout).starts_with("cd $ROOT/work && "));
    assert!(!s.path("ssh.json").exists());
    s.no_launch();
}
