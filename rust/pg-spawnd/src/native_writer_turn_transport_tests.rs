use super::*;

pub(in crate::native_writer_host) fn execute_with_disk_guard(
    host: &Host,
    session: Option<&str>,
    prompt: &str,
    disk_guard: impl Fn() -> Result<(), String>,
    probe: impl FnOnce(&Host, &Path, &Command) -> Result<(), String>,
) -> Result<String, String> {
    execute_transport(
        host,
        session,
        prompt,
        disk_guard,
        probe,
        None,
        |host, codex, session, directory| host.writer_command(codex, session, directory),
    )
}

#[cfg(unix)]
type FixtureCommand = fn(&Host, &Path, Option<&str>, &Path) -> Result<Command, String>;
#[cfg(unix)]
pub(super) fn execute_fixture(
    host: &Host,
    session: Option<&str>,
    prompt: &str,
    named: Option<NamedTurn<'_>>,
    fixture: FixtureCommand,
) -> Result<String, String> {
    execute_transport(
        host,
        session,
        prompt,
        || Ok(()),
        |_, _, _| Ok(()),
        named,
        fixture,
    )
}
#[cfg(unix)]
thread_local! {
    pub(super) static NAMED_FIXTURE: std::cell::Cell<Option<FixtureCommand>> = const { std::cell::Cell::new(None) };
}

#[cfg(unix)]
const FIXTURE_SESSION: &str = "01234567-89ab-4cde-8f01-0123456789ab";

#[cfg(unix)]
#[test]
fn named_transport_child() {
    let Ok(run) = std::env::var("PG_NAMED_TURN_FIXTURE") else {
        return;
    };
    let resume = std::env::var("PG_NAMED_TURN_RESUME").unwrap();
    let mut launches = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(Path::new(&run).join("launches"))
        .unwrap();
    writeln!(launches, "{resume}").unwrap();
    let mut stdout = std::io::stdout().lock();
    writeln!(
        stdout,
        "\n{}",
        json!({"type":"thread.started", "thread_id":FIXTURE_SESSION})
    )
    .unwrap();
    writeln!(stdout, "{}", json!({"type":"turn.started"})).unwrap();
    if resume.is_empty() {
        writeln!(stdout, "{}", json!({"type":"turn.failed", "timestamp":"2025-01-01T00:00:00Z", "error":{"message":"You've hit your usage limit. Try again at Jan 2nd, 2025 8:24 PM."}})).unwrap();
        stdout.flush().unwrap();
        std::process::exit(1);
    }
    writeln!(stdout, "{}", json!({"type":"turn.completed"})).unwrap();
}

#[cfg(unix)]
pub(super) fn retry_fixture_dir() -> tempfile::TempDir {
    let temp = std::env::temp_dir();
    let temp = temp.canonicalize().unwrap_or(temp);
    let slash_tmp = Path::new("/tmp").canonicalize().ok();
    // The retry guard treats both temporary roots as writable by the child.
    ["/var/tmp", "/dev/shm"]
        .into_iter()
        .filter_map(|path| Path::new(path).canonicalize().ok())
        .filter(|path| {
            !path.starts_with(&temp)
                && !slash_tmp.as_ref().is_some_and(|tmp| path.starts_with(tmp))
                && !path.ancestors().any(|part| part.join(".git").exists())
        })
        .find_map(|path| tempfile::tempdir_in(path).ok())
        .expect("an isolated temporary directory outside the writer's writable roots")
}

#[cfg(unix)]
#[test]
fn named_transport_parks_and_launches_exactly_one_saved_session() {
    const ROOT: &str = "PG_NAMED_TRANSPORT_TEST_ROOT";
    let Some(root) = std::env::var_os(ROOT) else {
        let root = retry_fixture_dir();
        let test = std::thread::current();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.env_clear();
        for key in ["PATH", "TMPDIR", "LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        pg_worker_core::git_test_support::configure(&mut command, root.path());
        let output = command
            .args(["--exact", test.name().unwrap(), "--nocapture"])
            .env(ROOT, root.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed; 0 failed"),
            "stdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let dir = tempfile::tempdir_in(root).unwrap();
    let (mut host, _, _) = fixture_host(&dir);
    host.run_id = "run-fixture".into();
    host.record_path = dir.path().join("runs/run-fixture/record.json");
    let run = host.record_path.parent().unwrap();
    fs::create_dir_all(run).unwrap();
    let run = run.canonicalize().unwrap();
    fs::write(&host.record_path, json!({"cargo_build": pg_worker_core::cargo_build_target::Placement::legacy(dir.path().canonicalize().unwrap().join("target"))}).to_string()).unwrap();
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), dir.path().join("codex")).unwrap();
    host.tool_path = std::env::join_paths(
        std::iter::once(dir.path().canonicalize().unwrap())
            .chain(std::env::split_paths(&host.tool_path)),
    )
    .unwrap()
    .into_string()
    .unwrap();
    NAMED_FIXTURE.set(Some(|_, codex, session, directory| {
        let mut command = Command::new(codex);
        let (_, module) = module_path!().split_once("::").unwrap();
        command
            .arg("--exact")
            .arg(format!("{module}::named_transport_child"))
            .arg("--nocapture")
            .env("PG_NAMED_TURN_FIXTURE", directory.canonicalize().unwrap())
            .env("PG_NAMED_TURN_RESUME", session.unwrap_or_default())
            .args(["--skip", "sandbox_workspace_write.writable_roots=[]"]);
        Ok(command)
    }));
    let mut verify = || Ok(retry_state_tests::binding());
    let parked = execute_bound(
        &host,
        None,
        "fixture",
        Some(NamedTurn {
            recover: false,
            verify: &mut verify,
        }),
    )
    .unwrap_err();
    assert!(parked.starts_with("writer_allowance_parked:"), "{parked}");
    assert_eq!(
        execute_bound(
            &host,
            None,
            "fixture",
            Some(NamedTurn {
                recover: true,
                verify: &mut verify
            })
        )
        .unwrap(),
        FIXTURE_SESSION
    );
    assert!(execute_bound(
        &host,
        None,
        "fixture",
        Some(NamedTurn {
            recover: true,
            verify: &mut verify
        })
    )
    .is_err());
    assert_eq!(
        fs::read_to_string(run.join("launches")).unwrap(),
        format!("\n{FIXTURE_SESSION}\n")
    );
    NAMED_FIXTURE.set(None);
}

#[cfg(unix)]
#[test]
fn batch_fix_writer_preflight_also_fences_legacy_and_resumed_turns() {
    for session in [None, Some("fixture")] {
        let dir = tempfile::tempdir().unwrap();
        let (mut host, _, _) = fixture_host(&dir);
        let run = host.record_path.parent().unwrap();
        fs::create_dir(run).unwrap();
        fs::write(
            &host.record_path,
            json!({"cargo_build": pg_worker_core::cargo_build_target::Placement::legacy(dir.path().join("target"))})
                .to_string(),
        ).unwrap();
        pg_worker_core::executable_test_support::write_private_executable(
            dir.path().join("codex"),
            "#!/bin/sh\necho launched\nexit 17\n",
        );
        host.tool_path = std::env::join_paths(
            std::iter::once(dir.path().to_path_buf()).chain(std::env::split_paths(&host.tool_path)),
        )
        .unwrap()
        .into_string()
        .unwrap();
        let error = execute_with_disk_guard(
            &host,
            session,
            "fixture",
            || Ok(()),
            |_, _, _| Err("preflight_approval: fixture".into()),
        )
        .unwrap_err();
        assert_eq!(error, "preflight_approval: fixture");
        assert!(!fs::read_to_string(run.join("native.log"))
            .unwrap()
            .contains("launched"));
    }
}
#[cfg(unix)]
use crate::native_writer_host::sandbox_tests::fixture_host;
#[cfg(unix)]
use serde_json::json;

#[cfg(unix)]
#[test]
fn native_preflight_rejects_interactive_approval_before_launching() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _, _) = fixture_host(&dir);
    fs::write(
        dir.path().join("config.toml"),
        "approval_policy = \"on-request\"\n",
    )
    .unwrap();
    let mut writer = Command::new("fixture-no-model");
    writer.env("CODEX_HOME", dir.path());
    let refusal = preflight(&host, Path::new("fixture-no-model"), &writer).unwrap_err();
    assert!(refusal.starts_with("preflight_approval:"), "{refusal}");
}

/// The sandbox process sees an existing leased target, or the turn stops before launching.
#[cfg(unix)]
#[test]
fn native_turn_creates_cargo_target_before_starting_codex() {
    use pg_worker_core::cargo_build_target::Placement;

    for blocked in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut host, _, _) = fixture_host(&dir);
        let run = host.record_path.parent().unwrap();
        fs::create_dir(run).unwrap();
        let parent = dir.path().join("admitted");
        let target = parent.join("target");
        if blocked {
            fs::write(&parent, "").unwrap();
        } else {
            fs::create_dir(&parent).unwrap();
        }
        fs::write(
            &host.record_path,
            json!({"cargo_build": Placement::legacy(target.clone())}).to_string(),
        )
        .unwrap();
        pg_worker_core::executable_test_support::write_executable(
            dir.path().join("codex"),
            "#!/bin/sh\necho launched\n[ -d \"$CARGO_TARGET_DIR\" ] || exit 9\nprintf '%s\\n' '{\"type\":\"thread.started\",\"thread_id\":\"fixture\"}' '{\"type\":\"turn.completed\"}'\n",
        );
        pg_worker_core::executable_test_support::write_executable(
            dir.path().join("df"),
            "#!/bin/sh\necho 'fixture 10485760 0 10485760 0% /'\n",
        );
        host.tool_path = std::env::join_paths(
            std::iter::once(dir.path().to_path_buf()).chain(std::env::split_paths(&host.tool_path)),
        )
        .unwrap()
        .into_string()
        .unwrap();
        let result = execute_with_disk_guard(
            &host,
            None,
            "fixture",
            || host.free()?.require(2),
            |_, _, _| Ok(()),
        );
        if blocked {
            let error = result.unwrap_err();
            assert_eq!(error.lines().count(), 1, "{error}");
            assert!(!fs::read_to_string(run.join("native.log"))
                .unwrap()
                .contains("launched"));
        } else {
            assert_eq!(result.as_deref(), Ok("fixture"), "{result:?}");
        }
    }
}
