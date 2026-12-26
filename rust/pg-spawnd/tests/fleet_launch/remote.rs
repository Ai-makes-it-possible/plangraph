use super::sandbox::{Launcher, Sandbox, LOCAL, PROMPT, REMOTE, SID};
use super::test_python;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::fs;
use std::path::{Component, Path};

#[path = "remote_admission.rs"]
mod admission;

const DRY: &str = "forwarded dry run\n";
const STARTED: &str = "remote stdout\nfleet-launch: started 12345678-1234-1234-1234-123456789abc\n";

fn placement(s: &Sandbox) {
    s.hosts(json!([
        {"name":LOCAL, "memory_floor_gib":0, "last_resort":true},
        {"name":"fixture-other", "ssh":"fixture-other", "memory_floor_gib":4},
        {"name":REMOTE, "ssh":"fixture-hop", "shell":"bash", "memory_source":"windows", "memory_floor_gib":12},
    ]));
    fs::write(s.path("memory-fixture-other"), "MemAvailable: 8388608 kB\n").unwrap();
    fs::write(s.path("memory-fixture-hop"), "MemAvailable: 33554432 kB\n").unwrap();
    fs::write(s.path("windows-kb"), "20971520\n").unwrap();
    fs::write(s.path("ssh.stdout"), DRY).unwrap();
}

pub fn check(launcher: &Launcher) {
    let s = Sandbox::new(launcher);
    placement(&s);
    let out = s.launch("writer").arg("--dry-run").output().unwrap();
    s.expect(&out, 0, DRY, "");
    let hop = s.json("ssh.json");
    let argv = hop["argv"].as_array().unwrap();
    assert_eq!(
        &argv[..5],
        &json!([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=5",
            "fixture-hop"
        ])
        .as_array()
        .unwrap()[..]
    );
    assert_eq!(argv.len(), 6);
    let command = argv[5].as_str().unwrap();
    if matches!(launcher, Launcher::Rust(_)) {
        assert!(
            command.contains("pg-spawnd session --forwarded-dry-run"),
            "{command}"
        );
    } else {
        assert!(command.starts_with("bash -lc 'python3 -c "));
        assert!(command.contains("import base64,sys;exec(base64.b64decode(sys.argv[1]))"));
    }
    let payload = hop["payload"].as_object().unwrap();
    let expected = include_str!("../fixtures/fleet-launch/remote-dry-run.json")
        .trim_end_matches('\n')
        .replace("$ROOT", s.path("").to_str().unwrap().trim_end_matches('/'));
    let expected = if matches!(launcher, Launcher::Rust(_)) {
        admission::expected_preview_wire(&s, &expected)
    } else {
        expected
    };
    assert_eq!(
        Value::Object(payload.clone()),
        serde_json::from_str::<Value>(&expected).unwrap()
    );
    assert_eq!(hop["wire"], expected);
    s.no_launch();
    if matches!(launcher, Launcher::Rust(_)) {
        super::check_destination_preview(&s, &hop["wire"]);
    }

    fs::write(s.path("windows-kb"), "12582912\n").unwrap();
    let out = s.launch("writer").arg("--dry-run").output().unwrap();
    let equal_floor = if matches!(launcher, Launcher::Rust(_)) {
        "skip fixture-remote: mem 12288 MiB < need 12289 MiB\n"
    } else {
        ""
    };
    s.expect(&out, 0, DRY, equal_floor);
    assert_eq!(s.json("ssh.json")["payload"]["host"], "fixture-other");
    s.no_launch();

    fs::write(s.path("windows-kb"), "11534336\n").unwrap();
    let out = s
        .launch("writer")
        .args(["--host", REMOTE, "--dry-run"])
        .output()
        .unwrap();
    let memory_refusal = if matches!(launcher, Launcher::Rust(_)) {
        "skip fixture-remote: mem 11264 MiB < need 12289 MiB\n"
    } else {
        "skip fixture-remote: MemAvailable 11264 MB < floor 12288 MB\n"
    };
    let placement_refusal = if matches!(launcher, Launcher::Rust(_)) {
        "fleet-launch: placement_unavailable: queue: no host admits (no queue)\n"
    } else {
        "fleet-launch: fixture-remote below memory floor: 11264 MB available, floor 12288 MB (no queue)\n"
    };
    s.expect(&out, 2, "", &format!("{memory_refusal}{placement_refusal}"));
    let out = s
        .launch("writer")
        .args(["--host", LOCAL, "--dry-run"])
        .output()
        .unwrap();
    s.expect(&out, 2, "", &format!("{memory_refusal}{}", concat!(
        "fleet-launch: refused: writer is a worker role and fixture-other has room; fixture-local is the last resort. ",
        "Launch with --host fixture-other (worktree on that host), or set FLEET_LAST_RESORT_REASON=<why it must run here>\n",
    )));
    let out = s
        .launch("writer")
        .args(["--host", LOCAL, "--dry-run"])
        .env("FLEET_LAST_RESORT_REASON", "fixture")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", s.normalize(&out.stderr));
    assert!(s
        .normalize(&out.stdout)
        .contains("--remote-control writer-0000"));
    s.no_launch();

    check_mirror(&s, matches!(launcher, Launcher::Rust(_)));
    admission::check_selection_errors(launcher);
    admission::check_local_memory(launcher);
    check_destination(launcher);
}

pub fn check_interruption(launcher: &Launcher) {
    let s = Sandbox::new(launcher);
    s.hosts(json!([{"name": REMOTE, "ssh": "fixture-hop", "memory_floor_gib": 0}]));
    fs::write(s.path("memory-fixture-hop"), "MemAvailable: 1024 kB\n").unwrap();
    fs::write(s.path("ssh-remove-after-probe"), "").unwrap();
    std::os::unix::fs::symlink(test_python::command().get_program(), s.path("bin/python3"))
        .unwrap();
    let out = s
        .launch("review")
        .args(["--host", REMOTE])
        .env("PATH", s.path("bin"))
        .output()
        .unwrap();
    s.expect(&out, 2, "", "fleet-launch: host fixture-remote launch uncertain; do not retry: [Errno 2] No such file or directory: 'ssh'\n");
    assert!(!s.path("child.json").exists());
    assert!(!s.path("ssh.json").exists());
    assert!(!s.path("state/launch").exists());
    assert_eq!(
        fs::read_to_string(s.path("state/session-seq")).unwrap(),
        "1"
    );

    let s = Sandbox::new(launcher);
    placement(&s);
    fs::write(s.path("ssh.stdout"), "remote output\n").unwrap();
    fs::write(s.path("ssh.stderr"), "fixture transport failure\n").unwrap();
    fs::write(s.path("ssh.rc"), "255").unwrap();
    let out = s
        .launch("writer")
        .args(["--host", REMOTE])
        .output()
        .unwrap();
    s.expect(&out, 255, "remote output\n", "fixture transport failure\n");
    assert!(!s.path("child.json").exists());
    assert!(!s.path("state/launch").exists());

    fs::remove_file(s.path("ssh.rc")).unwrap();
    fs::remove_file(s.path("ssh.stderr")).unwrap();
    let record = json!({"name": "writer", "session_name": "writer-0002",
        "seq": 2, "session_id": null, "job_id": null});
    let unknown = "fleet-launch: started-unknown writer-0002\n";
    fs::write(
        s.path("ssh.stdout"),
        format!("{unknown}FLEET_REMOTE_SPEC={record}\n"),
    )
    .unwrap();
    let out = s
        .launch("writer")
        .args(["--host", REMOTE])
        .output()
        .unwrap();
    if matches!(launcher, Launcher::Rust(_)) {
        s.expect(&out, 2, "", "fleet-launch: FAILED no session for writer-0002: remote launcher reported an unresolved session\n");
        assert!(!s.path("state/launch").exists());
        return;
    }
    s.expect(&out, 0, unknown, "");
    let mut role = record;
    role["host"] = json!(REMOTE);
    assert_eq!(s.json("state/launch/writer.json"), role);
    role["prompt_file"] = json!(s.path("prompt"));
    assert_eq!(s.json("state/launch/sessions/writer-0002.json"), role);
    assert!(!s.path("guard").exists());
}

fn check_mirror(s: &Sandbox, rust: bool) {
    fs::write(s.path("windows-kb"), "20971520\n").unwrap();
    let remote_spec = json!({
        "name":"writer", "session_name":"writer-0001", "seq":1,
        "session_id":SID, "host":"unexpected", "parent":"parent",
        "prompt_file":"remote-prompt.md"
    });
    fs::write(
        s.path("ssh.stdout"),
        format!("{STARTED}FLEET_REMOTE_SPEC={remote_spec}\n"),
    )
    .unwrap();
    fs::write(s.path("ssh.stderr"), "remote stderr\n").unwrap();
    let out = s
        .launch("writer")
        .args(["--host", REMOTE, "--parent", "parent"])
        .output()
        .unwrap();
    s.expect(&out, 0, STARTED, "remote stderr\n");
    assert_eq!(s.json("ssh.json")["payload"]["seq"], 1);
    assert_eq!(s.json("ssh.json")["payload"]["prompt"], PROMPT);
    let mut expected = remote_spec;
    expected["host"] = json!(REMOTE);
    assert_eq!(s.json("state/launch/writer.json"), expected);
    expected["prompt_file"] = json!(s.path("prompt"));
    assert_eq!(s.json("state/launch/sessions/writer-0001.json"), expected);
    assert_eq!(
        fs::read_to_string(s.path("state/launch/children/parent.txt")).unwrap(),
        "writer-0001\n"
    );
    assert!(!s.path("child.json").exists());

    fs::remove_file(s.path("prompt")).unwrap();
    fs::remove_file(s.path("ssh.json")).unwrap();
    let seq = fs::read_to_string(s.path("state/session-seq")).unwrap();
    let out = s
        .launch("writer")
        .args(if rust {
            vec!["--host", REMOTE]
        } else {
            vec!["--host", REMOTE, "--dry-run"]
        })
        .output()
        .unwrap();
    if rust {
        s.expect(
            &out,
            2,
            "",
            "fleet-launch: brief not found: [Errno 2] No such file or directory: '$ROOT/prompt'\n",
        );
        assert_eq!(
            fs::read_to_string(s.path("state/session-seq")).unwrap(),
            seq
        );
    } else {
        s.expect(&out, 2, "", "fleet-launch: host fixture-remote launch uncertain; do not retry: [Errno 2] No such file or directory: '$ROOT/prompt'\n");
    }
    assert!(!s.path("ssh.json").exists());
}

fn check_destination(launcher: &Launcher) {
    let s = Sandbox::new(launcher);
    placement(&s);
    let out = s
        .launch("writer")
        .args(["--host", REMOTE])
        .output()
        .unwrap();
    s.expect(&out, 0, DRY, "");
    let wire = s.json("ssh.json");
    let mut payload = wire["payload"].clone();
    assert_eq!(payload["seq"], 1);
    let prompt = if matches!(launcher, Launcher::Rust(_)) {
        "---\nname: fixture\n---\nCaller-local brief"
    } else {
        PROMPT
    };
    payload["prompt"] = json!(prompt);
    let command = wire["argv"][5].as_str().unwrap();
    let encoded = command
        .strip_suffix('\'')
        .unwrap()
        .rsplit_once(' ')
        .unwrap()
        .1;
    let receiver = String::from_utf8(STANDARD.decode(encoded).unwrap()).unwrap();
    let pinned = fs::read_to_string(s.path("router/bin/fleet_hosts.py"));
    if let Ok(pinned) = pinned {
        let required = pinned
            .split_once("    code = '''")
            .unwrap()
            .1
            .split_once("'''")
            .unwrap()
            .0;
        assert_eq!(receiver, required);
    }
    let install = super::sandbox::receiver_router(&receiver).unwrap();
    assert!(Path::new(&install)
        .components()
        .all(|part| matches!(part, Component::Normal(_))));
    let target = s.path("target").join(install).join("bin/fleet-launch");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    s.install_destination(target);

    // The receiver runs locally and exercises the forwarded launch contract.
    let mut policy = s.json("hosts.json");
    let destination = policy["hosts"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|host| host["name"] == REMOTE)
        .unwrap();
    destination["memory_floor_gib"] = json!(0);
    s.write_json("hosts.json", policy);

    if matches!(launcher, Launcher::Rust(_)) {
        fs::write(s.path("windows-kb"), "0").unwrap();
        let refused = s.deliver(encoded, &payload);
        assert_eq!(refused.status.code(), Some(2));
        assert!(s.normalize(&refused.stderr).contains("mem "), "{refused:?}");
        assert!(!s.path("child.json").exists());
        fs::write(s.path("windows-kb"), "20971520\n").unwrap();
        let work_free = s.path(&format!("work-free-{REMOTE}"));
        fs::write(&work_free, "0").unwrap();
        let refused = s.deliver(encoded, &payload);
        assert_eq!(refused.status.code(), Some(2));
        assert!(s
            .normalize(&refused.stderr)
            .contains("work disk (/fixture/work)"));
        assert!(!s.path("child.json").exists());
        fs::remove_file(work_free).unwrap();
    }
    let output = s.deliver(encoded, &payload);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        s.normalize(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    if matches!(launcher, Launcher::Rust(_)) {
        let log =
            fs::read_to_string(s.path("target-xdg/plangraph/placement/decisions.jsonl")).unwrap();
        let decision: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
        assert_eq!(decision["decision"]["host"], payload["host"]);
        let origin = fs::read_to_string(s.path("xdg/plangraph/placement/decisions.jsonl")).unwrap();
        let origin: Value = serde_json::from_str(origin.lines().last().unwrap()).unwrap();
        assert_eq!(decision["run_id"], origin["run_id"]);
        assert!(!s
            .path("target-xdg/plangraph/admission-ledger.json")
            .exists());
    }
    let stdout = s.normalize(&output.stdout);
    let (session, record) = stdout.split_once("FLEET_REMOTE_SPEC=").unwrap();
    assert_eq!(
        session,
        format!("{SID}\nfleet-launch: session writer-0001\nfleet-launch: started {SID}\n")
    );
    let record: Value = serde_json::from_str(record).unwrap();
    assert_eq!(record["host"], REMOTE);
    assert_eq!(record["seq"], 1);
    assert_eq!(
        record["prompt_file"],
        "$ROOT/target/.local/state/routing/launch/writer.remote-prompt.md"
    );
    assert_eq!(
        fs::read_to_string(s.path("target/.local/state/routing/launch/writer.remote-prompt.md"))
            .unwrap(),
        prompt
    );
    assert_eq!(
        fs::read_to_string(s.path("target/.local/state/routing/launch/writer.remote-mcp.json"))
            .unwrap(),
        "{}\n"
    );
    let child = s.json("child.json");
    assert_eq!(
        child["argv"].as_array().unwrap().last(),
        Some(&json!(prompt))
    );
    assert_eq!(child["forwarded"], Value::Null);
    super::dry_run::assert_fixed_permission_mode(
        "forwarded writer",
        child["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|arg| arg.as_str().unwrap()),
    );

    payload["argv"]
        .as_array_mut()
        .unwrap()
        .push(json!("--respawn"));
    let output = s.deliver(encoded, &payload);
    s.expect(
        &output,
        2,
        "",
        "fleet-launch: refused host fixture-remote: missing launch spec; no launch\n",
    );
}
