//! Codex turn transport and private follow-up briefs on the writer host.
use super::Host;
use pg_worker_core::writer_publish::COMMIT_REFUSAL;
use retry::{NamedTurn, Retry};
use serde_json::Value;
use std::{
    fs,
    io::{BufReader, Seek, SeekFrom, Write},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use turn_result::{turn_result, Failure};

#[path = "native_writer_turn_retry.rs"]
pub(super) mod retry;
#[path = "native_writer_turn_result.rs"]
mod turn_result;

pub(super) const LANGUAGE_BASE_ENV: &str = "PG_WRITER_LANGUAGE_BASE";
pub(super) const LANGUAGE_REFUSAL_ENV: &str = "PG_WRITER_LANGUAGE_REFUSAL";

/// Put the hook's record in the turn's writable directory, including under the lab jail.
fn language_refusal_path(host: &Host, directory: &Path) -> std::path::PathBuf {
    let path = if host.lab.enabled {
        "lab-tmp/language-refusal.json"
    } else {
        "language-refusal.json"
    };
    directory.join(path)
}

/// Supply the pinned base and the owned refusal record after filtering inherited variables.
pub(super) fn language_env(host: &Host, command: &mut Command, directory: &Path) {
    command
        .env(LANGUAGE_BASE_ENV, host.base_pin())
        .env(LANGUAGE_REFUSAL_ENV, language_refusal_path(host, directory))
        .env(COMMIT_REFUSAL, commit_refusal_path(host, directory));
}

/// Store commit diagnostics in the same writable turn directory as language refusals.
fn commit_refusal_path(host: &Host, directory: &Path) -> std::path::PathBuf {
    language_refusal_path(host, directory).with_file_name("commit-refusal.json")
}

/// Read the last commit-msg outcome in the current turn.
pub(super) fn commit_refusal(host: &Host) -> Result<Option<String>, String> {
    use pg_spawnd::record_file::{read_json, ReadError};
    let directory = host
        .record_path
        .parent()
        .ok_or("record directory missing")?;
    match read_json(&commit_refusal_path(host, directory)) {
        Err(ReadError::Missing) => Ok(None),
        Ok(Value::String(refusal)) if !refusal.is_empty() => Ok(Some(refusal)),
        _ => Err("invalid writer commit refusal record".into()),
    }
}

/// Clear any diagnostics from an earlier turn before opening a writer session.
fn clear_hook_refusals(host: &Host) -> Result<(), String> {
    let directory = host
        .record_path
        .parent()
        .ok_or("record directory missing")?;
    for path in [
        language_refusal_path(host, directory),
        commit_refusal_path(host, directory),
    ] {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("clear writer hook refusal: {error}")),
        }
    }
    Ok(())
}

/// Retrieve the refusal left by the commit hook during the completed turn.
pub(super) fn language_refusal(host: &Host) -> Result<Option<String>, String> {
    use pg_spawnd::record_file::{read_json, ReadError};
    let directory = host
        .record_path
        .parent()
        .ok_or("record directory missing")?;
    match read_json(&language_refusal_path(host, directory)) {
        Ok(Value::String(refusal)) if !refusal.is_empty() => Ok(Some(refusal)),
        Err(ReadError::Missing) => Ok(None),
        _ => Err("invalid writer language refusal record".into()),
    }
}

fn follow_up_payload(
    host: &Host,
    directory: &Path,
    session: Option<&str>,
    prompt: &str,
) -> Result<String, String> {
    let turn = format!("{prompt}\nReview directory: {}\n", host.reviews.display());
    if session.is_none() {
        return Ok(turn);
    }
    let mut file = tempfile::Builder::new()
        .prefix("follow-up-")
        .suffix(".md")
        .tempfile_in(directory)
        .map_err(|e| format!("follow-up brief: {e}"))?;
    write!(file, "{}\n\n# Follow-up\n\n{turn}", host.brief)
        .and_then(|()| file.as_file().sync_all())
        .map_err(|e| format!("follow-up brief: {e}"))?;
    let path = file
        .into_temp_path()
        .keep()
        .map_err(|e| format!("follow-up brief: {e}"))?;
    let path = serde_json::to_string(&path).map_err(|e| format!("follow-up brief path: {e}"))?;
    Ok(format!("Read follow-up brief at {path}\n"))
}

/// Run a turn under the live host disk stop floor.
pub(super) fn execute(host: &Host, session: Option<&str>, prompt: &str) -> Result<String, String> {
    execute_bound(host, session, prompt, None)
}

/// Run a named write or its explicitly requested recovery through the existing Codex transport.
pub(super) fn execute_bound(
    host: &Host,
    session: Option<&str>,
    prompt: &str,
    named: Option<NamedTurn<'_>>,
) -> Result<String, String> {
    execute_transport(
        host,
        session,
        prompt,
        || host.free()?.require(2),
        preflight,
        named,
    )
}

/// Preflight a turn before launching it and check the disk floor while the child runs.
#[cfg(test)]
pub(super) fn execute_with_disk_guard(
    host: &Host,
    session: Option<&str>,
    prompt: &str,
    disk_guard: impl Fn() -> Result<(), String>,
    probe: impl FnOnce(&Host, &Path, &Command) -> Result<(), String>,
) -> Result<String, String> {
    execute_transport(host, session, prompt, disk_guard, probe, None)
}

fn execute_transport(
    host: &Host,
    session: Option<&str>,
    prompt: &str,
    disk_guard: impl Fn() -> Result<(), String>,
    probe: impl FnOnce(&Host, &Path, &Command) -> Result<(), String>,
    named: Option<NamedTurn<'_>>,
) -> Result<String, String> {
    let directory = host
        .record_path
        .parent()
        .ok_or("record directory missing")?;
    let retry = named
        .map(|scope| {
            Retry::open(
                directory,
                &host.run_id,
                scope.recover,
                chrono::Utc::now().timestamp(),
            )
            .map(|retry| (scope, retry))
        })
        .transpose()?;
    let pinned = retry
        .as_ref()
        .and_then(|(_, retry)| retry.session())
        .map(str::to_owned);
    if retry.is_some() && session.is_some_and(|id| pinned.as_deref() != Some(id)) {
        return Err("named writer turn cannot choose another session".into());
    }
    let session = pinned.as_deref().or(session);
    let prompt = if pinned.is_some() {
        "Continue the interrupted write in this session. Inspect the existing work and resume from the saved progress. Finish the original assignment and its required checks."
    } else {
        prompt
    };
    // The run's log exists for every turn asked for, also one refused while taking its leases.
    let log_path = directory.join("native.log");
    let mut log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| e.to_string())?;
    #[cfg(test)]
    let stand_in = retry.is_none().then(super::test_seam::turn).flatten();
    #[cfg(test)]
    let use_real_turn = stand_in.is_none();
    #[cfg(not(test))]
    let use_real_turn = true;
    let _guard = use_real_turn
        .then(|| {
            host.lock_worktree(super::lease_wait::Needs {
                target: true,
                ..Default::default()
            })
        })
        .transpose()?;
    if retry.is_none() {
        clear_hook_refusals(host)?;
    }
    #[cfg(test)]
    if let Some(argv) = stand_in {
        return super::test_seam::run_turn_stand_in(host, &argv, session);
    }
    // The caller PATH recorded at admission selects Codex for every launch and resume.
    let codex = crate::native_writer_tool::resolve(host.tool_path.as_ref(), &host.cwd)?;
    let log_start = log.metadata().map_err(|e| e.to_string())?.len();
    let mut command = host.writer_command(&codex, session, directory)?;
    let pin = host.cargo_build()?;
    let mut capture = retry
        .as_ref()
        .map(|(_, retry)| {
            retry.verify_capture_scope(&command, &host.cwd)?;
            retry.capture()
        })
        .transpose()?;
    probe(host, &codex, &command)?;
    let stream = match &capture {
        Some(capture) => capture.writer(),
        None => log.try_clone(),
    }
    .map_err(|e| e.to_string())?;
    command
        .stderr(stream.try_clone().map_err(|e| e.to_string())?)
        .stdout(stream);
    let payload = follow_up_payload(host, directory, session, prompt)?;
    let mut input = tempfile::tempfile_in(directory).map_err(|e| e.to_string())?;
    input
        .write_all(payload.as_bytes())
        .map_err(|e| e.to_string())?;
    input.rewind().map_err(|e| e.to_string())?;
    command.stdin(Stdio::from(input));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        #[cfg(target_os = "linux")]
        {
            let supervisor = std::process::id();
            // SAFETY: the child calls only kernel operations before exec.
            unsafe {
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() as u32 != supervisor {
                        return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                    }
                    Ok(())
                });
            }
        }
    }
    pin.revalidate().map_err(|e| e.to_string())?;
    let reservation = retry
        .map(|(scope, retry)| {
            let reservation = retry.arm(&mut *scope.verify)?;
            clear_hook_refusals(host)?;
            Ok::<_, String>((scope.verify, reservation))
        })
        .transpose()?;
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let result = (|| -> Result<String, Failure> {
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                break status;
            }
            disk_guard()?;
            if let Some(capture) = capture.as_mut() {
                capture.mirror(&mut log).map_err(|e| e.to_string())?;
            }
            std::thread::sleep(Duration::from_secs(1));
        };
        if let Some(capture) = capture.as_mut() {
            return turn_result(
                capture.reader().map_err(|e| e.to_string())?,
                status,
                session,
            );
        }
        let mut log = fs::File::open(&log_path).map_err(|e| e.to_string())?;
        log.seek(SeekFrom::Start(log_start))
            .map_err(|e| e.to_string())?;
        turn_result(BufReader::new(log), status, session)
    })();
    if result.is_err() {
        #[cfg(unix)]
        unsafe {
            libc::killpg(child.id() as i32, libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    if let Some(mut capture) = capture {
        capture.mirror(&mut log).map_err(|e| e.to_string())?;
        if let (
            Some((verify, reservation)),
            Err(Failure::Quota {
                limit,
                interruption: Some(stop),
            }),
        ) = (reservation, &result)
        {
            let parked = reservation
                .park(verify, stop.session.clone(), stop.retry_at, capture)
                .map_err(|reason| format!("{} Cannot park writer: {reason}", limit.error()))?;
            if parked {
                return Err(retry::wait_reason(stop.retry_at));
            }
        }
    }
    result.map_err(|failure| failure.to_string())
}

/// Test the resolved Codex executable and its sandbox in the actual writer checkout.
fn preflight(host: &Host, codex: &Path, writer: &Command) -> Result<(), String> {
    let setting = |name: &str| {
        writer
            .get_envs()
            .find(|(key, _)| *key == name)
            .map_or_else(
                || std::env::var_os(name),
                |(_, value)| value.map(ToOwned::to_owned),
            )
            .filter(|value| !value.is_empty())
    };
    let codex_home = setting("CODEX_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            setting("HOME")
                .or_else(|| setting("USERPROFILE"))
                .map(|home| std::path::PathBuf::from(home).join(".codex"))
        })
        .ok_or("preflight_approval: Codex settings home is unavailable")?;
    if !pg_worker_core::host_readiness::unattended_codex_approval(&codex_home) {
        return Err(
            "preflight_approval: the unattended writer requires approval_policy=never".into(),
        );
    }
    let mut command = pg_worker_core::writer_families::python_command(host.python_src.as_deref());
    command
        .current_dir(&host.cwd)
        .env("PATH", &host.tool_path)
        .args(["-c", "import sys; from plangraph.spawner.launch_spec import native_codex_preflight; sys.exit(native_codex_preflight(sys.argv[1:]))"])
        .arg(codex)
        .arg(&host.state);
    for option in writer
        .get_args()
        .filter(|arg| arg.to_string_lossy().starts_with("sandbox_"))
    {
        command.arg("-c").arg(option);
    }
    let output = pg_worker_core::host_command::capture(&mut command, Duration::from_secs(1500))
        .map_err(|error| format!("preflight_shell: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(stderr
        .lines()
        .find(|line| line.starts_with("preflight_"))
        .unwrap_or("preflight_shell: native preflight process failed")
        .to_owned())
}

#[cfg(all(test, unix))]
#[path = "native_writer_turn_retry_tests.rs"]
mod retry_tests;

#[cfg(all(test, unix))]
#[path = "native_writer_turn_state_tests.rs"]
mod retry_state_tests;

#[cfg(all(test, unix))]
mod tests {
    use super::*;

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
                std::iter::once(dir.path().to_path_buf())
                    .chain(std::env::split_paths(&host.tool_path)),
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
    use crate::native_writer_host::sandbox_tests::fixture_host;
    use serde_json::json;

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
                std::iter::once(dir.path().to_path_buf())
                    .chain(std::env::split_paths(&host.tool_path)),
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
}
