//! Exercise deferred activation and starter takeover under CPU pressure.
use super::{
    admission_cutoff, bind_fixture_admission, registered_batch_steps_command, spawnd_env,
    standalone_resume, Fixture,
};
use serde_json::json;
use std::{fs, path::Path, process::Command};

/// A pinned live starter owns admission. Its exit leaves the sampled admission resumable.
#[test]
fn admitted_batch_steps_resumes_before_the_first_saved_step() {
    batch_steps_under_pressure(true, true);
}

/// Taking over a deferred admission requires its first CPU sample.
#[test]
fn deferred_batch_steps_takeover_checks_cpu() {
    batch_steps_under_pressure(true, false);
}

/// A deferred fresh start reports CPU pressure with the binding refusal exit code.
#[test]
fn fresh_batch_steps_reports_cpu_refusal_with_exit_two() {
    batch_steps_under_pressure(false, false);
}

/// Exercise both first activation and recovery of a saved admission on a busy host.
fn batch_steps_under_pressure(recover: bool, sampled: bool) {
    use pg_worker_core::{
        executable_test_support::write_private_executable,
        run::{chain_record, group_unix::proc_start_time},
    };
    let fixture = Fixture::new();
    let (mut command, _) = standalone_resume(&fixture);
    let mut request = bind_fixture_admission(&fixture);
    let proc = fixture.root().join("proc");
    fs::create_dir_all(proc.join("pressure")).unwrap();
    fs::write(proc.join("pressure/cpu"), "some avg60=20.00 total=1\n").unwrap();
    command.env("PLANGRAPH_PROC_ROOT", proc);
    let token = fixture.root().join("token");
    fs::write(&token, "fixture-token").unwrap();
    command
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", &token);
    write_private_executable(
        fixture.root().join("bin/pg"),
        r#"#!/bin/sh
case "$1" in
    whoami) printf '%s' '{"name":"fixture-claimant"}';;
    release)
        test "$3:$PG_EPOCH" = demo:ONE:7 || exit 97
        printf '%s\n' "$3:$PG_EPOCH" >> "$PG_TOKEN_FILE.released"
        printf '{}';;
    *) exit 99;;
esac
"#,
    );
    write_private_executable(
        fixture.root().join("bin/curl"),
        r#"#!/bin/sh
case "$*" in
    *' key=demo:ONE '*'/v1/show') ;;
    *) exit 99;;
esac
printf '%s\n' '{"key":"demo:ONE","state":"claimed","claimed_by":"fixture-claimant","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}'
"#,
    );
    let path = fixture.request().with_file_name("record.json");
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record.as_object_mut().unwrap().remove("batch_steps_file");
    record["registration_work_deadline_ns"] = json!(u64::try_from(
        std::time::Duration::from_secs_f64(admission_cutoff::local_cutoff(60.0)).as_nanos()
    )
    .unwrap());
    let mut child = Command::new("sh")
        .args(["-c", "read -r line || :"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let starter = child.id();
    let started = proc_start_time(Path::new("/proc"), starter).unwrap();
    for (field, value) in [
        ("registration_starter_pid", json!(starter)),
        ("registration_starter_start", json!(started)),
        ("supervisor_pid", json!(starter)),
        ("supervisor_pid_start", json!(started)),
    ] {
        if recover {
            record[field] = value;
        }
    }
    if sampled {
        request["start"] = json!(true);
    }
    request["record"] = record.clone();
    fs::write(fixture.request(), request.to_string()).unwrap();
    fs::write(&path, record.to_string()).unwrap();
    let status = || {
        let output = Command::new(spawnd_env::spawnd_binary())
            .env_clear()
            .env("HOME", fixture.root())
            .env("PLANGRAPH_HOST_NAME", "fixture")
            .env("PLANGRAPH_SPAWN_STATE", fixture.root())
            .args(["status", "run-fixture"])
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&output.stdout)
            .unwrap_or_else(|_| panic!("{output:?}"))
    };
    let mut command = if recover {
        command
    } else {
        registered_batch_steps_command(&command, &fixture)
    };
    let live = command.output().unwrap();
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    let activation = if recover {
        assert_eq!(live.status.code(), Some(2), "{live:?}");
        assert!(String::from_utf8_lossy(&live.stderr).contains("writer awaits its supervisor"));
        assert!(!fixture.steps().exists());

        let reconciled = status();
        assert_eq!(reconciled["status"], "failed", "{reconciled}");
        assert!(reconciled["reason"]
            .as_str()
            .unwrap()
            .contains("starter exited"));

        command.output().unwrap()
    } else {
        live
    };
    if !sampled {
        assert_eq!(activation.status.code(), Some(2), "{activation:?}");
        assert!(
            String::from_utf8_lossy(&activation.stderr).contains("cpu_short:"),
            "{activation:?}"
        );
        let refused = status();
        assert_eq!(refused["status"], "refused", "{refused}");
        assert_eq!(refused["exit_code"], 2, "{refused}");
        assert!(!fixture.steps().exists());
        let releases = fs::read_to_string(token.with_extension("released"))
            .unwrap_or_else(|error| panic!("{error}: {activation:?}"));
        assert_eq!(releases, "demo:ONE:7\n");
        let admission =
            chain_record::read::<chain_record::Admission>(fixture.root(), "run-fixture")
                .unwrap()
                .unwrap();
        assert_eq!(admission.common.state, "released");
        let replay = command.output().unwrap();
        assert_eq!(replay.status.code(), Some(2), "{replay:?}");
        assert!(
            String::from_utf8_lossy(&replay.stderr).contains("cpu_short:"),
            "{replay:?}"
        );
        assert_eq!(
            fs::read_to_string(token.with_extension("released")).unwrap(),
            releases
        );
        return;
    }
    let steps: serde_json::Value = serde_json::from_slice(
        &fs::read(fixture.steps()).unwrap_or_else(|_| panic!("{activation:?}")),
    )
    .unwrap();
    assert_eq!(steps["rows"][0]["step"]["type"], "claim", "{activation:?}");
    assert_eq!(
        steps["rows"][0]["step"]["result"]["status"], "completed",
        "{steps}"
    );
    assert!(!fixture.root().join("repo/fixture-keeper-calls").exists());
    assert!(!token.with_extension("released").exists());
}
