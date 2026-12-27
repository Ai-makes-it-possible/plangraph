use super::*;

/// Exercise a legacy seat registry with no opted-in remote and no peer evidence.
fn local_only(switch: Value, public: Option<Value>, counter: &str, reading: Value, reason: &str) {
    let fleet = Fleet::new(&["worker"]);
    let root = fleet.root.path();
    let mut hosts = json!({
        "version":1, "self":"origin", "hosts":[
            {"id":"origin", "transport":"local", "os":"linux", "roles":["implement","review"],
             "state_dir":root, "caps":{"mem_floor_mb":1},
             "warmup":{"ramp_mb":{"implement":1024,"review":512}},
             "repos":{"plangraph":{"root":root}}},
            {"id":"worker", "transport":"ssh", "repos":{"plangraph":{"root":"/fixture/worker"}}}
        ]
    });
    if !switch.is_null() {
        hosts["hosts"][1]["remote_placement"] = switch;
    }
    if let Some(public) = public {
        hosts["public_repos"] = public;
    }
    let path = root.join("config/plangraph/hosts.json");
    fs::write(&path, hosts.to_string()).unwrap();
    let probe = choice(
        fleet
            .command(&["probe", "--json", "--resources-only", "--host-id", "origin"])
            .env("PLANGRAPH_PROBE_REGISTRY", &path),
    );
    assert_eq!(probe["writers_running"], 0, "{probe}");
    fleet.host("origin", 0.0, 0, 0, Some(80 << 30));
    fs::remove_file(root.join("host-ready/origin.json")).unwrap();
    update_probe(&fleet, "origin", |probe| probe["release"] = Value::Null);
    pg_worker_core::executable_test_support::write_executable(
        root.join("pg-spawnd"),
        "#!/bin/sh\nexec cat \"$FIXTURE_FLEET/origin.json\"\n",
    );
    pg_worker_core::executable_test_support::write_executable(
        root.join("ssh"),
        "#!/bin/sh\ntouch \"$FIXTURE_FLEET/probed-remote\"\nexit 1\n",
    );
    let request = json!(["review", "origin", null,
        [null, 30000, {}, false, {"worker":{}}, {}, null], root, false, {}, false, [512, 1]]);
    let admitted = choose(&fleet, &request);
    assert_eq!(admitted[1]["host"], "origin", "{admitted}");
    assert_eq!(decisions(root)[0]["measured_hosts"], 1);
    update_probe(&fleet, "origin", |probe| probe[counter] = reading);
    let refused = choose(&fleet, &request);
    assert!(refused[1]["host"].is_null(), "{refused}");
    assert!(
        refused[1]["reason"].as_str().unwrap().contains(reason),
        "{refused}"
    );
    assert!(!root.join("probed-remote").exists());
}

/// An arrival checks live CPU even when the worker has no routes in its registry.
#[test]
fn seat_registry_forwarded_checks_cpu_with_empty_or_missing_registry() {
    let fleet = Fleet::new(&[]);
    let root = fleet.root.path();
    fleet.host("origin", 100.0, 0, 0, Some(80 << 30));
    pg_worker_core::executable_test_support::write_executable(
        root.join("pg-spawnd"),
        r#"#!/bin/sh
if [ "$1" = probe ]; then exec cat "$FIXTURE_FLEET/origin.json"; fi
exec "$FIXTURE_FLEET/real-spawnd" "$@"
"#,
    );
    std::os::unix::fs::symlink(spawnd_env::spawnd_binary(), root.join("real-spawnd")).unwrap();
    let mut command = super::super::test_python::command();
    super::super::test_python::copy_command_env(&fleet.command(&[]), &mut command);
    let output = command
        .current_dir(root)
        .env("PLANGRAPH_HOST_NAME", "origin")
        .env("PLANGRAPH_ADMISSION_WAIT_S", "0")
        .env_remove("PLANGRAPH_PLACED_HOST")
        .args([
            "-c",
            r#"
import json
import os
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
from plangraph.spawner import host_ready, seat_spawn
root = Path.cwd()
service = SimpleNamespace(state=root, runner=SimpleNamespace(default_cwd=None))
registry = root / 'config/plangraph/hosts.json'
closed = dict(version=1, self='origin', hosts=[
    dict(id='origin', transport='local', os='linux', roles=['review'], state_dir=str(root),
         caps=dict(mem_floor_mb=1), warmup=dict(ramp_mb=dict(review=512))),
    dict(id='worker', transport='ssh', os='linux', caps=dict(mem_floor_mb=1),
         repos=dict(plangraph=dict(root='/fixture/worker')))])
errors = []
with (patch.object(host_ready, 'local_disk_admission', return_value=(None, None)),
      patch.object(seat_spawn, 'resources', return_value=(0, 30000))):
    for hosts in (closed['hosts'], [], None):
        if hosts is None:
            registry.unlink()
        else:
            registry.write_text(json.dumps(dict(closed, hosts=hosts)))
        os.environ.pop('PLANGRAPH_PLACED_HOST', None)
        local = seat_spawn.admit(service, {'role': 'review'}, card={})
        if local is not None:
            errors.append(('origin should use caller readings', local))
        os.environ['PLANGRAPH_PLACED_HOST'] = 'origin'
        refusal = seat_spawn.admit(service, {'role': 'review'}, card={})
        if not refusal or refusal['status'] != 'refused' or 'CPU closed' not in refusal['reason']:
            errors.append(('destination should refuse live CPU load', hosts, refusal))
assert not errors, errors
"#,
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// Missing switches and an omitted public list keep the live local CPU check.
#[test]
fn seat_registry_local_checks_cpu_with_omitted_public_list() {
    local_only(Value::Null, None, "load1", json!(100.0), "CPU closed");
}

/// Explicitly closed switches and an empty public list keep the live local memory check.
#[test]
fn seat_registry_local_checks_memory_with_empty_public_list() {
    local_only(
        json!(false),
        Some(json!([])),
        "mem_available_mb",
        json!(1),
        "mem 1 MiB",
    );
}

/// A public repository cannot open a missing switch or bypass the local disk check.
#[test]
fn seat_registry_local_checks_disk_with_public_repository() {
    local_only(
        Value::Null,
        Some(json!(["plangraph"])),
        "work_free_bytes",
        json!(0),
        "work disk",
    );
}

/// The live command reports a broken file so only the launcher chooses compatibility admission.
#[test]
fn seat_registry_local_reports_unreadable_and_malformed_input() {
    let fleet = Fleet::new(&[]);
    let path = fleet.root.path().join("config/plangraph/hosts.json");
    let request = json!([
        "review",
        "origin",
        null,
        [null, 30000, {}, false, {}, {}, null],
        null,
        true,
        {},
        false,
        [512, 1]
    ]);
    fs::write(&path, "{").unwrap();
    let malformed = choose(&fleet, &request);
    assert!(malformed[1]["host"].is_null(), "{malformed}");
    assert!(
        malformed[1]["reason"]
            .as_str()
            .unwrap()
            .starts_with("placement_unavailable: invalid host registry JSON"),
        "{malformed}"
    );

    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let unreadable = choose(&fleet, &request);
    assert!(unreadable[1]["host"].is_null(), "{unreadable}");
    assert_eq!(
        unreadable[1]["reason"],
        "placement_unavailable: host registry could not be read"
    );
}

/// A seat arrival records a target recheck rather than another origin choice.
#[test]
fn seat_target_recheck_is_marked_in_the_journal() {
    let fleet = Fleet::new(&[]);
    fleet.host("origin", 0.0, 0, 0, Some(80 << 30));
    pg_worker_core::executable_test_support::write_executable(
        fleet.root.path().join("pg-spawnd"),
        "#!/bin/sh\nexec cat \"$FIXTURE_FLEET/origin.json\"\n",
    );
    let request = json!([
        "review",
        "origin",
        null,
        [null, 30000, {}, false, {}, {}, null],
        null,
        false,
        {},
        false,
        [1024, 1024]
    ]);
    assert_eq!(choose(&fleet, &request)[1]["host"], "origin");
    let mut command = fleet.command(&[]);
    command.env("PLANGRAPH_PLACED_HOST", "origin");
    assert_eq!(
        choose_with_command(&fleet, command, &request)[1]["host"],
        "origin"
    );
    let decisions = decisions(fleet.root.path());
    assert_eq!(decisions.len(), 2);
    assert_ne!(decisions[0]["target_recheck"], true);
    assert_eq!(decisions[1]["target_recheck"], true);
}
