use super::*;

fn fixture_probe(id: &str) -> Result<HostProbe, HostProbeError> {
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
        writers_running: None,
        writer_places: None,
        windows_free_mb: None,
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
            |_| { Err(HostProbeError::Invalid("MemTotal:")) }
        ),
        2
    );
}

#[test]
fn fixture_probe_succeeds_with_one_json_object() {
    let (result, out) = call(&["probe", "--json", "--host-id", "code"]);
    assert_eq!(result, Ok(()));
    assert!(out.ends_with('\n'), "one trailing newline");
    let body = out.trim_end_matches('\n');
    assert!(!body.contains('\n'), "exactly one line");
    let value: serde_json::Value = serde_json::from_str(body).expect("exactly one JSON object");
    assert!(value.is_object());
    assert_eq!(value["host_id"], "code");
    assert_eq!(value["os"], "fixture");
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
