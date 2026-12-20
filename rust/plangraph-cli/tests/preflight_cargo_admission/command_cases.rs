use super::{regressions::wait_for_file, script, Fixture};
use pg_worker_core::{cargo_build_target, cargo_cache};
use serde_json::json;
use std::{
    env, fs,
    os::unix::ffi::OsStringExt,
    path::Path,
    process,
    time::{Duration, Instant},
};

/// Read the deadline that the Python caller will apply to this argv.
fn caller_timeout(fixture: &Fixture, command: &[&str]) -> String {
    let (status, _, output) = fixture
        .native(&["data", "preflight-caller-timeout"], |_| {
            json!([command, 1])
        })
        .finish();
    assert!(status.success(), "{output}");
    output.trim().into()
}

/// Reporting and formatting paths complete under the caller's bound during contention.
#[test]
fn cargo_inspection_and_formatting_run_while_the_target_is_leased() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    let _lease = cargo_cache::try_exclusive_lease(&fixture.target())
        .unwrap()
        .unwrap();
    script(&root.join("bin/cargo"), "printf 'ordinary: %s\\n' \"$*\"");
    for args in [
        &["--color", "always", "fmt"][..],
        &["-q", "fmt"][..],
        &["-v", "fmt"][..],
        &["-vV"][..],
        &["--list"][..],
        &["version"][..],
        &["build", "--version"][..],
        &["build", "-V"][..],
        &["build", "-qh"][..],
        &["--config", "alias.extra='build'", "metadata"][..],
        &["--color=always", "locate-project"][..],
    ] {
        let cargo = [&["cargo"][..], args].concat();
        assert_eq!(caller_timeout(&fixture, &cargo), "1.0", "{cargo:?}");
        let launch = [&["preflight-process"][..], &cargo].concat();
        let (status, rows, detail) = fixture
            .native(&launch, |env| json!([root, env, 2, process::id()]))
            .finish();
        assert!(
            status.success() && rows.is_empty() && detail.contains("ordinary:"),
            "{detail}"
        );
    }
}

/// Assert that parsing and launch use the same Cargo deadline and refusal decision.
#[test]
fn opaque_and_malformed_env_wrappers_refuse_before_launch() {
    let fixture = Fixture::new();
    for prefix in [
        &["-S", "cargo build"][..],
        &["-Scargo build"],
        &["--split-string", "cargo build"],
        &["--split-string=cargo build"],
        &["-a", "alt", "cargo", "build"],
        &["--argv0", "alt", "cargo", "build"],
        &["--argv0=alt", "cargo", "build"],
        &["env", "--unknown", "cargo", "build"],
        &["-u"],
        &["--unset="],
        &["-C", ""],
        &["-C", ".", "--chdir=.", "cargo", "build"],
        &["--", "-i", "cargo", "build"],
        &["KEY=value", "-i", "cargo", "build"],
        &["=invalid", "cargo", "build"],
    ] {
        let command = [&["env"][..], prefix].concat();
        assert_eq!(caller_timeout(&fixture, &command), "1.0", "{command:?}");
        let args = [&["preflight-process"][..], &command].concat();
        let (status, rows, detail) = fixture
            .native(&args, |env| {
                json!([fixture.dir.path(), env, 1, process::id()])
            })
            .finish();
        assert_eq!(status.code(), Some(1), "{command:?}: {detail}");
        assert!(rows.is_empty(), "{command:?}");
        assert_eq!(
            detail.trim(),
            "preflight-process: unsupported or malformed env wrapper prefix",
            "{command:?}"
        );
        assert!(!fixture.dir.path().join("native.children").exists());
    }
}

/// Check nested chdirs, unsets, and assignments at the admitted child.
#[test]
fn cargo_env_prefix_edits_the_child_and_resolves_relative_targets() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    fs::create_dir(root.join("rust/nested")).unwrap();
    let cargo = root.join("bin/cargo");
    script(&cargo, "printf '%s\\n' \"$PWD|$CARGO_TARGET_DIR|${FIXTURE_ROOT-unset}|${HOME-unset}|${FIXTURE_REQUEST-unset}|${MARKER-unset}|${EMPTY-unset}\"");
    let command = [
        "env",
        "--ignore-environment",
        "-C",
        "rust",
        "FIXTURE_ROOT=outer",
        "HOME=outer",
        "MARKER=outer",
        "env",
        "--chdir=nested",
        "-u",
        "FIXTURE_ROOT",
        "--unset=HOME",
        "--",
        "MARKER=inner=value",
        "EMPTY=",
        "CARGO_TARGET_DIR=target",
        cargo.to_str().unwrap(),
        "build",
        "--",
        "-h",
    ];
    assert_eq!(caller_timeout(&fixture, &command), "null");
    let args = [&["preflight-process"][..], &command].concat();
    let (status, rows, detail) = fixture
        .native(&args, |env| json!([root, env, 2, process::id()]))
        .finish();
    assert!(status.success() && rows.is_empty(), "{detail}");
    assert_eq!(
        detail.trim(),
        format!(
            "{0}|{0}/target|unset|unset|unset|inner=value|",
            root.canonicalize().unwrap().join("rust/nested").display()
        )
    );
}

/// A cleared child still uses the original launcher binding and placement pin.
#[test]
fn wrapped_cargo_waits_for_the_same_target() {
    let fixture = Fixture::new();
    let command = [
        "env",
        "-i",
        "env",
        "--",
        "MARKER=present",
        "cargo",
        "clippy",
    ];
    let _lease = cargo_cache::try_exclusive_lease(&fixture.target())
        .unwrap()
        .unwrap();
    assert_eq!(caller_timeout(&fixture, &command), "null");
    let args = [&["preflight-process"][..], &command].concat();
    let run = fixture.native(&args, |mut env| {
        let root = fixture.dir.path();
        env["PLANGRAPH_PREFLIGHT_BINDING"] = json!(json!({"root": root,
            "base": fixture.base, "head": fixture.head, "checkout": fixture.head})
        .to_string());
        env[cargo_build_target::PIN_ENV] = json!(serde_json::to_string(
            &cargo_build_target::Placement::legacy(fixture.target()),
        )
        .unwrap());
        json!([root, env, 1, process::id()])
    });
    let wait = run.row("wait", "target_busy");
    let end = run.row("terminal", "child_failed");
    assert_eq!(wait["request_id"], end["request_id"]);
    assert!(end["pid"].is_null());
    assert!(!run.finish().0.success());
    assert!(!fixture.dir.path().join("native.children").exists());
}

#[test]
fn slow_passing_clippy_and_test_use_the_native_deadline() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    for verb in ["clippy", "test"] {
        let command = ["cargo", verb];
        assert_eq!(caller_timeout(&fixture, &command), "null", "{verb}");
        script(&root.join("bin/cargo"), "sleep 0.12");
        let started = Instant::now();
        let run = fixture.native(&["preflight-process", "cargo", verb], |env| {
            json!([root, env, 2, process::id()])
        });
        let active = run.row("active", "spawned");
        let end = run.row("terminal", "completed");
        assert_eq!(end["request_id"], active["request_id"]);
        assert_eq!(end["exit_code"], 0);
        let (status, rows, detail) = run.finish();
        assert!(status.success() && rows.is_empty(), "{detail}");
        assert!(started.elapsed() > Duration::from_millis(60));
    }
}

/// The standalone policy gate discards inherited admission authority in this fixture.
#[test]
fn policy_check_accepts_a_non_unicode_inherited_environment() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    let path = env::join_paths(
        std::iter::once(root.join("bin")).chain(env::split_paths(&env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["ci", "preflight-policy-check"])
        .arg(root)
        .arg(&fixture.base)
        .arg(process::id().to_string())
        .current_dir(root)
        .env("PATH", path)
        .env("HOME", root)
        .env("PLANGRAPH_CARGO_TARGET_DIR", fixture.target())
        .env("FIXTURE_ROOT", root)
        .env("FIXTURE_REQUEST", "non-unicode")
        .env("FIXTURE_BLOCK", "")
        .env(
            "PREFLIGHT_NON_UNICODE",
            std::ffi::OsString::from_vec(vec![0xff]),
        )
        .env_remove(cargo_build_target::PIN_ENV)
        .env_remove(cargo_build_target::BUILD_MOUNTS)
        .env_remove("PLANGRAPH_PREFLIGHT_BINDING")
        .output()
        .unwrap();
    let detail = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{detail}");
    assert!(detail.contains("\"reason\":\"completed\""), "{detail}");
}

/// Standalone placement uses request mount settings and validates an empty percentage.
#[test]
fn standalone_mount_selection_uses_the_request_environment() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    let mount = root.join("build-mount");
    let target = mount.join("plangraph/cargo-target");
    fs::create_dir_all(&target).unwrap();
    let trace = root.join("mount-trace");
    let run = fixture.native_configured(
        &["preflight-process", "cargo", "test"],
        |command| {
            command
                .env("PG_TEST_BUILD_MOUNT", &mount)
                .env(cargo_build_target::PIN_ENV, "invalid supervisor pin");
        },
        |mut env| {
            env[cargo_build_target::BUILD_MOUNTS] = json!(mount);
            env["FIXTURE_TRACE"] = json!(trace);
            json!([root, env, 15, process::id()])
        },
    );
    let active = run.row("active", "spawned");
    let terminal = run.row("terminal", "completed");
    assert_eq!(terminal["request_id"], active["request_id"]);
    let (status, _, detail) = run.finish();
    assert!(status.success(), "{detail}");
    let trace = fs::read_to_string(trace).unwrap();
    assert_eq!(trace.trim().split('|').nth(1), target.to_str());

    let (status, rows, detail) = fixture
        .native(&["preflight-process", "cargo", "test"], |mut env| {
            env[cargo_build_target::BUILD_MOUNTS] = json!(mount);
            env["PLANGRAPH_DISK_MIN_FREE_PERCENT"] = json!("");
            json!([root, env, 15, process::id()])
        })
        .finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(rows.is_empty());
    assert_eq!(detail.trim(), "disk_low: invalid free percentage");
}

#[test]
fn preflight_overrides_private_target_and_holds_shared_lease() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    let target = fixture.target();
    let private = root.join("private");
    let trace = root.join("build-trace");
    let config = root.join("rust/.config/nextest.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        &config,
        "[profile.default]\nslow-timeout = { period = '2s', terminate-after = 1 }\n",
    )
    .unwrap();
    fs::write(
        root.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"fixture-toolchain\"\n",
    )
    .unwrap();
    script(
        &root.join("bin/plangraph"),
        r#"
if [ "$1" = rust-build ] && [ "$2" = env ]; then
    printf 'CARGO_INCREMENTAL=1\nCARGO_BUILD_JOBS=7\n'
fi
"#,
    );
    let configure = |command: &mut process::Command| {
        command
            .env("CARGO_TARGET_DIR", &private)
            .env("FIXTURE_TRACE", &trace)
            .env("RUSTC_WRAPPER", "fixture-rustc-wrapper")
            .env_remove("RUSTUP_TOOLCHAIN")
            .env_remove("RUSTUP_HOME")
            .env_remove("PLANGRAPH_CARGO_TARGET_CAP_GB");
    };
    let run = fixture.start_configured("shared", "nextest", &fixture.head, false, configure);
    let policy = run.row("active", "spawned");
    let policy_end = run.row("terminal", "completed");
    assert_eq!(policy["step"], "policy_build");
    assert_eq!(policy["request_id"], policy_end["request_id"]);
    let lint = run.row("active", "spawned");
    assert_eq!(
        run.row("terminal", "completed")["request_id"],
        lint["request_id"]
    );
    let nextest = run.row("active", "spawned");
    assert_eq!(nextest["step"], "rust");
    assert_eq!(nextest["target_id"], policy["target_id"]);
    assert!(cargo_cache::try_exclusive_lease(&target).unwrap().is_none());
    wait_for_file(&trace);
    fixture.release("shared");
    assert_eq!(
        run.row("terminal", "completed")["request_id"],
        nextest["request_id"]
    );
    let (status, rows, detail) = run.finish();
    assert!(status.success() && rows.is_empty(), "{detail}");
    let trace = fs::read_to_string(&trace).unwrap();
    let mut commands = trace
        .lines()
        .map(|line| line.split('|').collect::<Vec<_>>());
    let build = commands.next().unwrap();
    assert!(build[0].starts_with("build "));
    assert_eq!(
        Path::new(build[1]).parent(),
        Some(target.join("policy-bin").as_path())
    );
    assert_eq!(&build[2..], &["1", "7", "fixture-toolchain"]);
    let lint = commands.next().unwrap();
    assert!(lint[0].starts_with("clippy "));
    let nextest = commands.next().unwrap();
    assert_eq!(nextest[0], format!("nextest run --config-file {} --profile default --no-fail-fast --no-tests=warn --color never -p fixture", config.display()));
    assert_eq!(
        &nextest[1..],
        &[target.to_str().unwrap(), "1", "7", "fixture-toolchain"]
    );
    assert!(commands.next().is_none());
    assert!(!private.exists());
    assert!(cargo_cache::try_exclusive_lease(&target).unwrap().is_some());

    let run = fixture.start_configured("over-cap", "", &fixture.head, false, |command| {
        configure(command);
        command.env("PLANGRAPH_CARGO_TARGET_CAP_GB", "0");
    });
    let end = run.row("terminal", "admission_failed");
    assert!(end["pid"].is_null());
    assert_eq!(run.finish().0.code(), Some(1));
    assert!(!root.join("over-cap.children").exists());
}

#[test]
fn unavailable_policy_planner_is_reported_as_a_family_failure_in_lane_mode() {
    let fixture = Fixture::new();
    let root = fixture.dir.path();
    let wrapper = root.join("bin/ci-wrapper");
    script(
        &wrapper,
        r#"
if [ "$*" = 'ci data preflight-policy-command' ]; then
    echo 'policy planner unavailable' >&2
    exit 2
fi
exec "$FIXTURE_CI" "$@"
"#,
    );
    let (status, rows, detail) = fixture
        .start_configured("unavailable-plan", "", &fixture.head, true, |command| {
            command
                .env("PLANGRAPH_CI_BIN", &wrapper)
                .env("FIXTURE_CI", env!("CARGO_BIN_EXE_plangraph"));
        })
        .finish();
    assert_eq!(status.code(), Some(1), "{detail}");
    assert!(rows.is_empty(), "{detail}");
    assert!(
        detail.contains("FAIL policy ") && detail.contains("policy planner unavailable"),
        "{detail}"
    );
    assert!(!detail.contains("Traceback"), "{detail}");
}
