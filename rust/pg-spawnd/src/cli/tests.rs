use super::*;

fn fixture_probe(id: &str, _: ProbeVolumes<'_>) -> Result<HostProbe, HostProbeError> {
    Ok(HostProbe {
        host_id: id.into(),
        os: "fixture".into(),
        mem_total_mb: 2,
        mem_available_mb: 1,
        swap_total_mb: 0,
        swap_free_mb: 0,
        cpus: 1,
        load1: None,
        load5: None,
        load15: None,
        psi_mem_avg10: None,
        psi_cpu_avg10: None,
        swap_in_pages: None,
        swap_in_pages_per_s: None,
        psi_io_avg10: None,
        pressure_error: None,
        work_free_bytes: None,
        cargo_free_bytes: None,
        cargo_tools_ok: None,
        work_drive: None,
        cargo_drive: None,
        work_floor_bytes: None,
        work_disk_refusal: None,
        writers_running: None,
        writer_places: None,
        windows_free_mb: None,
        release: None,
        ts_ms: 0,
    })
}

fn call(args: &[&str]) -> (Result<(), String>, String) {
    let mut out = Vec::new();
    let result = execute(
        args.iter().map(OsString::from).collect(),
        &mut out,
        fixture_probe,
    );
    (result, String::from_utf8(out).expect("utf-8"))
}

#[test]
fn native_resume_refuses_unknown_run() {
    let temp = tempfile::tempdir().unwrap();
    let (result, output) = call(&[
        "resume",
        "run-fixture",
        "--state",
        temp.path().to_str().unwrap(),
        "--prompt-file",
        "unused",
    ]);
    assert_eq!(result, Err("unknown run id".into()));
    assert!(output.is_empty());
}

#[test]
fn probe_error_exits_two() {
    assert_eq!(
        run(
            ["probe", "--json", "--host-id", "code"].map(OsString::from),
            |_, _| { Err(HostProbeError::Invalid("MemTotal:")) }
        ),
        2
    );
}

/// The injected parser fixture stays independent of a matching registry and its run inventory.
#[test]
fn fixture_probe_succeeds_with_one_json_object() {
    if std::env::var_os("PG_FIXTURE_PROBE_CHILD").is_none() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("plangraph");
        std::fs::create_dir(&config).unwrap();
        std::fs::write(config.join("hosts.json"), serde_json::json!({
                "version":1,"self":"fixture-probe","hosts":[{
                    "id":"fixture-probe","aliases":[],"transport":"local","os":"linux",
                "state_dir":home.path().join("state"),"repos":{},
                "roles":["implement"],"session_mb":1024,
                "caps":{"max_runs":2,"max_writers":2,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
                "warmup":{"warmup_s":120,"ramp_mb":{"implement":1024}}
            }]
        }).to_string()).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "cli::tests::fixture_probe_succeeds_with_one_json_object",
            ])
            .env("PG_FIXTURE_PROBE_CHILD", "1")
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .env("XDG_CONFIG_HOME", home.path())
            .env("PLANGRAPH_SPAWN_STATE", home.path().join("state"))
            .env("PLANGRAPH_WORKTREE_MOUNTS", "")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
        return;
    }
    let (result, out) = call(&["probe", "--json", "--host-id", "fixture-probe"]);
    assert_eq!(result, Ok(()));
    assert!(out.ends_with('\n'), "one trailing newline");
    let body = out.trim_end_matches('\n');
    assert!(!body.contains('\n'), "exactly one line");
    let value: serde_json::Value = serde_json::from_str(body).expect("exactly one JSON object");
    assert!(value.is_object());
    assert_eq!(value["host_id"], "fixture-probe");
    assert_eq!(value["os"], "fixture");
    assert!(value["writers_running"].is_null(), "{value}");
}

#[test]
fn help_as_first_arg_prints_usage_and_exits_zero() {
    let (result, out) = call(&["--help"]);
    assert_eq!(result, Ok(()));
    assert!(out.contains(USAGE));
    let (result, out) = call(&["-h"]);
    assert_eq!(result, Ok(()));
    assert!(out.contains(USAGE));
}

#[test]
fn help_as_verb_first_arg_prints_usage_and_exits_zero() {
    for verb in ["probe", "serve", "shim"] {
        for flag in ["--help", "-h"] {
            let (result, out) = call(&[verb, flag]);
            assert_eq!(result, Ok(()), "{verb} {flag}");
            assert!(out.contains(USAGE));
        }
    }
}

#[test]
fn help_elsewhere_is_unknown_flag_exits_two() {
    for args in [
        &["probe", "--json", "--help"][..],
        &["probe", "--host-id", "code", "--help"][..],
        &["probe", "--json", "--host-id", "code", "-h"][..],
    ] {
        let (result, _) = call(args);
        assert_eq!(result, Err("unknown or duplicate flag".into()), "{args:?}");
        assert_eq!(run(args.iter().map(OsString::from), fixture_probe), 2);
    }
}

#[test]
fn help_as_host_id_value_is_that_value() {
    for flag in ["-h", "--help"] {
        let args = ["probe", "--json", "--host-id", flag];
        let (result, out) = call(&args);
        assert_eq!(result, Err("missing or invalid --host-id".into()));
        assert!(out.is_empty(), "no usage for {flag} as value");
    }
}

#[test]
fn unknown_verb_exits_two_with_usage() {
    let (result, _) = call(&["frobnicate"]);
    assert_eq!(result, Err(USAGE.into()));
    let (result, _) = call(&[]);
    assert_eq!(result, Err(USAGE.into()));
}
