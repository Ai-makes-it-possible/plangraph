use super::super::sandbox::REMOTE;
use super::*;

pub(super) fn check_forward(launcher: &Launcher) {
    let s = sandbox(launcher);
    s.hosts(json!([{"name": REMOTE, "ssh": "fixture-hop", "memory_floor_gib": 0}]));
    fs::write(s.path("memory-fixture-hop"), "MemAvailable: 1048576 kB\n").unwrap();
    fs::write(s.path("ssh.stdout"), "forwarded\n").unwrap();
    let out = launch(&s).args(["--host", REMOTE]).output().unwrap();
    s.expect(&out, 0, "forwarded\n", "");
    let wire = s.json("ssh.json");
    let payload = &wire["payload"];
    let prompt = payload["prompt"].as_str().unwrap();
    assert!(prompt.starts_with(&format!("Restart from handoff {}.", s.path(NEW).display())));
    assert!(
        prompt.contains("550000") && prompt.contains("600000"),
        "{prompt}"
    );
    let argv = payload["argv"].as_array().unwrap();
    assert_eq!(
        (&argv[2], &argv[3]),
        (&json!("requested-model"), &json!("high"))
    );
    assert!(argv
        .windows(2)
        .any(|pair| pair == ["--ctx-guard", "550000,600000"]));
    assert_eq!(payload["spec"]["ctx_guard_source"], "operator");
    assert_eq!(
        payload["spec"]["ctx_guard"],
        json!({"handoff": 550000, "hard": 600000})
    );
    let out = launch(&s)
        .args(["--host", REMOTE, "--ctx-guard", "425000,500000"])
        .output()
        .unwrap();
    s.expect(&out, 0, "forwarded\n", "");
    let wire = s.json("ssh.json");
    let payload = &wire["payload"];
    assert!(payload["prompt"]
        .as_str()
        .unwrap()
        .contains("Caps: handoff 425000, hard 500000."));
    let argv = payload["argv"].as_array().unwrap();
    let mut guards = argv.windows(2).filter(|pair| pair[0] == "--ctx-guard");
    assert_eq!(guards.next().unwrap()[1], "425000,500000");
    assert!(guards.next().is_none());

    fs::remove_file(s.path("ssh.json")).unwrap();
    fs::write(
        s.path("prompt"),
        format!("Restart from handoff {}.", s.path(OLD).display()),
    )
    .unwrap();
    // A stale restart line cannot override the newest handoff when forwarding.
    let out = launch(&s).args(["--host", REMOTE]).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(s
        .normalize(&out.stderr)
        .contains("warning: prompt text is outdated"));
    let wire = s.json("ssh.json");
    let prompt = wire["payload"]["prompt"].as_str().unwrap();
    assert!(
        prompt.starts_with(&format!("Restart from handoff {}.", s.path(NEW).display())),
        "{prompt}"
    );
}

pub(super) fn check_policy_caps(launcher: &Launcher) {
    for forwarded in [true, false] {
        let s = sandbox(launcher);
        let mut record = s.json("state/launch/review.json");
        record["ctx_guard_source"] = json!("role");
        s.write_json("state/launch/review.json", record);
        let mut policy = s.json("router/ops/fleet-launch-policy.json");
        policy["caps"]["roles"]["review"] = json!({"handoff": 450000, "hard": 510000});
        s.write_json("router/ops/fleet-launch-policy.json", policy);
        let mut command = launch(&s);
        if forwarded {
            s.hosts(json!([{"name": REMOTE, "ssh": "fixture-hop", "memory_floor_gib": 0}]));
            fs::write(s.path("memory-fixture-hop"), "MemAvailable: 1048576 kB\n").unwrap();
            fs::write(s.path("ssh.stdout"), "forwarded\n").unwrap();
            command.args(["--host", REMOTE]);
        }
        let out = command.output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", s.normalize(&out.stderr));
        if forwarded {
            let wire = s.json("ssh.json");
            let payload = &wire["payload"];
            assert!(!payload["argv"]
                .as_array()
                .unwrap()
                .iter()
                .any(|arg| arg == "--ctx-guard"));
            assert!(payload["prompt"]
                .as_str()
                .unwrap()
                .contains("Caps: handoff 450000, hard 510000."));
        } else {
            let record = s.json("state/launch/review.json");
            assert_eq!(
                record["launched_caps"],
                json!({"handoff": 450000, "hard": 510000})
            );
            assert!(record["ctx_guard_source"].is_null());
        }
    }
}
