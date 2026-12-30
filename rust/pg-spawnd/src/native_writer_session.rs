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
use turn_result::{turn_result_at, Failure};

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
    #[cfg(all(test, unix))]
    if let Some(fixture) = tests::NAMED_FIXTURE.get() {
        return tests::execute_fixture(host, session, prompt, named, fixture);
    }
    execute_transport(
        host,
        session,
        prompt,
        || host.free()?.require(2),
        preflight,
        named,
        |host, codex, session, directory| host.writer_command(codex, session, directory),
    )
}

#[cfg(test)]
pub(super) use tests::execute_with_disk_guard;

fn execute_transport(
    host: &Host,
    session: Option<&str>,
    prompt: &str,
    disk_guard: impl Fn() -> Result<(), String>,
    probe: impl FnOnce(&Host, &Path, &Command) -> Result<(), String>,
    named: Option<NamedTurn<'_>>,
    command_for: fn(&Host, &Path, Option<&str>, &Path) -> Result<Command, String>,
) -> Result<String, String> {
    let directory = host
        .record_path
        .parent()
        .ok_or("record directory missing")?;
    let retry = named
        .map(|scope| {
            Retry::read(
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
    clear_hook_refusals(host)?;
    #[cfg(test)]
    if let Some(argv) = stand_in {
        return super::test_seam::run_turn_stand_in(host, &argv, session);
    }
    // The caller PATH recorded at admission selects Codex for every launch and resume.
    let codex = crate::native_writer_tool::resolve(host.tool_path.as_ref(), &host.cwd)?;
    let log_start = log.metadata().map_err(|e| e.to_string())?.len();
    let mut command = command_for(host, &codex, session, directory)?;
    let pin = host.cargo_build()?;
    let mut capture = None;
    let retry = retry
        .map(|(scope, retry)| {
            let lock = retry.lock(&command, &host.cwd)?;
            capture = Some(retry.capture()?);
            Ok::<_, String>((scope, retry, lock))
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
    let guarded = retry.is_some();
    let mut child = None;
    let launch = || {
        let reservation = retry
            .map(|(scope, retry, lock)| {
                let reservation = retry.arm(lock, &mut *scope.verify)?;
                Ok::<_, String>((scope.verify, reservation))
            })
            .transpose()?;
        let process = child.insert(command.spawn().map_err(|e| e.to_string())?);
        let status = loop {
            if let Some(status) = process.try_wait().map_err(|e| e.to_string())? {
                break status;
            }
            disk_guard()?;
            if let Some(capture) = capture.as_mut() {
                capture.mirror(&mut log).map_err(|e| e.to_string())?;
            }
            std::thread::sleep(Duration::from_secs(1));
        };
        let result = if let Some(capture) = capture.as_mut() {
            capture.mirror(&mut log).map_err(|e| e.to_string())?;
            capture.result(status, session)
        } else {
            let mut log = fs::File::open(&log_path).map_err(|e| e.to_string())?;
            log.seek(SeekFrom::Start(log_start))
                .map_err(|e| e.to_string())?;
            turn_result_at(BufReader::new(log), status, session, None::<fn(u64) -> i64>)
        };
        Ok((reservation, result))
    };
    let outcome = if guarded {
        crate::gitconfig_guard::turn::guard(&host.cwd, launch)
    } else {
        launch()
    };
    if let Some(child) = child
        .as_mut()
        .filter(|_| !matches!(outcome, Ok((_, Ok(_)))))
    {
        #[cfg(unix)]
        unsafe {
            libc::killpg(child.id() as i32, libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    let (reservation, result) =
        outcome.map_err(|error| match capture.take().map(retry::Capture::retain) {
            Some(Ok(path)) => format!(
                "{error}; private writer output retained at {}",
                path.display()
            ),
            Some(Err(retain)) => format!("{error}; sync retained writer output: {retain}"),
            None => error,
        })?;
    if let Some(capture) = capture {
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
    result.map_err(Failure::reason)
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

#[cfg(test)]
#[path = "native_writer_turn_transport_tests.rs"]
mod tests;
