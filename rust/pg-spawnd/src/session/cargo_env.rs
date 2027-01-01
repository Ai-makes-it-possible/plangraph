//! Cargo target environment of a launched session: the host's shared target, never a checkout's.
use std::{
    ffi::{OsStr, OsString},
    path::Path,
};
#[cfg(test)]
use std::{fs, path::PathBuf};

use pg_worker_core::cargo_run_target::WriterSlot;
#[cfg(target_os = "linux")]
use pg_worker_core::{cargo_build_target::Placement, cargo_cache};

type CargoEnv = Vec<(&'static str, OsString)>;

/// Only repository sessions own a writer build slot.
pub(super) fn writer_checkout(cwd: &Path) -> bool {
    cwd.canonicalize().is_ok_and(|cwd| {
        cwd.ancestors()
            .any(|path| path.join(".git").is_file() || path.join(".git/HEAD").is_file())
    })
}

pub(super) fn writer_slot(cwd: &Path, predecessor: Option<&str>) -> Result<WriterSlot, String> {
    let state = super::external_run::spawner_state().map_err(|error| error.to_string())?;
    WriterSlot::acquire_session(
        cwd,
        &state,
        // An empty value is no request: the fleet writer gets its default target.
        std::env::var_os("CARGO_TARGET_DIR")
            .filter(|value| !value.is_empty())
            .as_deref(),
        predecessor,
    )
    .map_err(|error| error.to_string())
}

/// The background launcher returns as soon as the session exists. Its supervisor keeps the
/// open lock until the lifecycle record releases ownership.
pub(super) fn supervise(slot: &mut WriterSlot, run: &str) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["session", "--hold-cargo-lease", run])
        .process_group(0)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    slot.hand_off(&mut command, run)
}

/// Hold the writer lease in the detached session supervisor.
pub(super) fn hold(args: &[String]) -> std::io::Result<i32> {
    let [run, target] = args else {
        return Err(std::io::Error::other(
            "invalid session Cargo lease arguments",
        ));
    };
    let state = super::external_run::spawner_state()?;
    let mut ticks = 0u32;
    WriterSlot::hold(&state, run, Path::new(target), || {
        if ticks.is_multiple_of(STOP_RETRY_TICKS) {
            retry_stop(&state, run);
        }
        ticks = ticks.wrapping_add(1);
    })?;
    Ok(0)
}

/// A launch whose background job did not acknowledge its stop leaves the job as a survivor.
/// The supervisor asks again until the job is stopped, then releases the record.
pub(super) fn retry_stop(state: &Path, run: &str) -> bool {
    use pg_worker_core::run::{lifecycle, record::run_dir};
    use serde_json::{json, Value};
    let Ok(path) = run_dir(state, run).map(|dir| dir.join("record.json")) else {
        return false;
    };
    let Some(record) = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    else {
        return false;
    };
    let stop = &record["background_stop"];
    let (Some(program), Some(job), Some(cwd), Some(tool_path)) = (
        stop["program"].as_str(),
        stop["job"].as_str(),
        stop["cwd"].as_str(),
        stop["path"].as_str(),
    ) else {
        return false;
    };
    if record["background_stop_acknowledged"] != false
        || record["survivors"] != json!([job])
        || !record["status"]
            .as_str()
            .is_some_and(|status| status == "failed")
    {
        return false;
    }
    if !stop_job(program, job, cwd, tool_path) {
        return false;
    }
    let mut after = record.clone();
    after["survivors"] = json!([]);
    after["background_stop_acknowledged"] = json!(true);
    lifecycle::publish_recovered(state, &path, &record, &after).is_ok()
}

/// Ask the background job to stop; true when the launcher acknowledged.
pub(super) fn stop_job(program: &str, job: &str, cwd: &str, tool_path: &str) -> bool {
    super::process::capture(
        std::process::Command::new(program)
            .args(["stop", job])
            .current_dir(cwd)
            .env("PATH", tool_path)
            .env_remove("FLEET_FORWARDED")
            .stdin(std::process::Stdio::null()),
        None,
        std::time::Duration::from_secs(5),
    )
    .is_ok_and(|output| output.status.success())
}

/// The lifecycle fields of a background job that had no session: an unacknowledged stop keeps
/// the job as a survivor, so the Cargo lease stays until the supervisor proves it ended.
pub(super) fn stop_record(
    stopped: bool,
    program: &str,
    job: &str,
    cwd: &str,
    tool_path: &str,
) -> Vec<(&'static str, serde_json::Value)> {
    use serde_json::json;
    let mut fields = vec![
        ("background_job_id", json!(job)),
        ("background_stop_acknowledged", json!(stopped)),
    ];
    if !stopped {
        fields.push(("survivors", json!([job])));
        fields.push((
            "background_stop",
            json!({"program": program, "job": job, "cwd": cwd, "path": tool_path}),
        ));
    }
    fields
}

/// The binding of an overlapping successor waits beside its pending launch record until the
/// restart controller confirmed the session.
pub(super) fn defer_binding(
    spec_path: &Path,
    session: &str,
    run: &str,
    binding: &Path,
    saved: &[u8],
) -> std::io::Result<()> {
    let doc = serde_json::json!({
        "session_id": session, "run": run, "path": binding, "saved": saved,
    });
    pg_worker_core::run::record_io::atomic_write_private(
        &spec_path.with_extension("binding.json"),
        &serde_json::to_vec(&doc).map_err(std::io::Error::other)?,
    )
}

/// The supervisor asks a job to stop again about every half minute.
const STOP_RETRY_TICKS: u32 = 30;

#[cfg(target_os = "linux")]
pub(super) fn lease(
    pin: Option<&Placement>,
) -> std::io::Result<Option<(Option<cargo_cache::BuildMount>, cargo_cache::CacheLease)>> {
    pin.map(|pin| cargo_cache::build_writer_lease(pin, &pin.primary))
        .transpose()
}

#[cfg(target_os = "linux")]
pub(super) fn launch_env(home: &Path, cwd: &Path) -> Result<(CargoEnv, Option<Placement>), String> {
    use pg_worker_core::cargo_build_target::{self, BUILD_MOUNTS, PIN_ENV};
    let vars = if std::env::var_os(PIN_ENV).is_some()
        || std::env::var_os(BUILD_MOUNTS).is_some_and(|value| !value.is_empty())
    {
        let pin = cargo_build_target::resolve_child().map_err(|error| error.to_string())?;
        let encoded = serde_json::to_string(&pin).map_err(|error| error.to_string())?;
        let target = pin.primary.clone().into_os_string();
        return Ok((
            pg_worker_core::cargo_caller_env::target_vars(Path::new(&target))
                .into_iter()
                .chain([(PIN_ENV, encoded.into())])
                .collect(),
            Some(pin),
        ));
    } else {
        target_env(
            std::env::var_os("CARGO_TARGET_DIR").as_deref(),
            std::env::var_os("PLANGRAPH_CARGO_TARGET_DIR").as_deref(),
            home,
            cwd,
        )?
    };
    Ok((vars, None))
}

/// `CARGO_TARGET_DIR` (and `PLANGRAPH_CARGO_TARGET_DIR`, for children that resolve it themselves)
/// of a session started here. `PLANGRAPH_CARGO_TARGET_DIR` in the host environment names the
/// host's target, for example on its data drive; without it the default shared target applies. A
/// `CARGO_TARGET_DIR` already set by the caller is kept.
pub(super) fn target_env(
    inherited: Option<&OsStr>,
    configured: Option<&OsStr>,
    home: &Path,
    cwd: &Path,
) -> Result<Vec<(&'static str, OsString)>, String> {
    if inherited.is_some_and(|value| !value.is_empty()) {
        return Ok(vec![]);
    }
    let target = pg_worker_core::cargo_cache::shared_target_from(configured, home, cwd)
        .map_err(|error| format!("shared cargo target: {error}"))?;
    let [main, _, plangraph] = pg_worker_core::cargo_caller_env::target_vars(&target);
    Ok(vec![main, plangraph])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stuck_record(dir: &Path, script: &str) -> (PathBuf, PathBuf) {
        let state = dir.join("state");
        let record = state.join("runs/run-stuck1/record.json");
        fs::create_dir_all(record.parent().unwrap()).unwrap();
        let program = dir.join("claude");
        pg_worker_core::executable_test_support::write_executable(
            &program,
            format!(
                "#!/bin/sh\necho \"$@\" > '{}/asked'\n{script}\n",
                dir.display()
            ),
        );
        let row = serde_json::json!({
            "run_id": "run-stuck1", "status": "failed", "started": 1.0, "ended": 2.0,
            "survivors": ["job1"], "background_stop_acknowledged": false,
            "background_stop": {
                "program": program, "job": "job1", "cwd": dir, "path": "/usr/bin:/bin"
            },
        });
        fs::write(&record, serde_json::to_vec(&row).unwrap()).unwrap();
        (state, record)
    }

    #[test]
    fn a_job_that_stops_later_releases_the_record_and_its_cargo_slot() {
        let dir = tempfile::tempdir().unwrap();
        let (state, record) = stuck_record(dir.path(), "exit 1");
        let read = || -> serde_json::Value {
            serde_json::from_slice(&fs::read(&record).unwrap()).unwrap()
        };
        assert!(
            !retry_stop(&state, "run-stuck1"),
            "a refused stop keeps the survivor"
        );
        assert_eq!(read()["survivors"], serde_json::json!(["job1"]));

        let (state, record) = stuck_record(&dir.path().join("second"), "exit 0");
        assert!(retry_stop(&state, "run-stuck1"));
        let row: serde_json::Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
        assert_eq!(row["background_stop_acknowledged"], true);
        assert_eq!(row["survivors"], serde_json::json!([]));
        let asked = fs::read_to_string(dir.path().join("second/asked")).unwrap();
        assert_eq!(asked.trim(), "stop job1");
    }

    #[test]
    fn an_unstopped_job_without_a_session_stays_a_survivor_with_its_stop_command() {
        let kept = stop_record(false, "claude", "job1", "/work", "/bin");
        let get = |key: &str| {
            kept.iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(get("survivors"), Some(serde_json::json!(["job1"])));
        assert_eq!(
            get("background_stop_acknowledged"),
            Some(serde_json::json!(false))
        );
        assert_eq!(get("background_stop").unwrap()["job"], "job1");
        let done = stop_record(true, "claude", "job1", "/work", "/bin");
        assert!(done.iter().all(|(name, _)| *name != "survivors"));
    }

    fn pairs(env: Vec<(&'static str, OsString)>) -> Vec<(&'static str, String)> {
        env.into_iter()
            .map(|(k, v)| (k, v.to_string_lossy().into_owned()))
            .collect()
    }

    #[test]
    fn a_configured_data_drive_target_is_what_the_session_builds_into() {
        let home = Path::new("/srv/fixture-home");
        let cwd = Path::new("/work/tree");
        let env = target_env(None, Some(OsStr::new("/mnt/data/cargo-target")), home, cwd).unwrap();
        assert_eq!(
            pairs(env),
            [
                ("CARGO_TARGET_DIR", "/mnt/data/cargo-target".into()),
                (
                    "PLANGRAPH_CARGO_TARGET_DIR",
                    "/mnt/data/cargo-target".into()
                )
            ]
        );
        let home_relative =
            target_env(None, Some(OsStr::new("~/cache/target")), home, cwd).unwrap();
        assert_eq!(pairs(home_relative)[0].1, "/srv/fixture-home/cache/target");
    }

    #[test]
    fn the_default_is_the_shared_target_and_a_caller_setting_wins() {
        let home = Path::new("/srv/fixture-home");
        let cwd = Path::new("/work/tree");
        let env = target_env(None, None, home, cwd).unwrap();
        assert_eq!(
            pairs(env)[0].1,
            "/srv/fixture-home/.cache/plangraph/cargo-target"
        );
        let kept = target_env(
            Some(OsStr::new("/already/set")),
            Some(OsStr::new("/mnt/data/cargo-target")),
            home,
            cwd,
        )
        .unwrap();
        assert!(kept.is_empty());
        assert_eq!(
            target_env(Some(OsStr::new("")), None, home, cwd)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn an_unresolvable_user_home_is_an_error_not_a_target() {
        let home = Path::new("/srv/fixture-home");
        let cwd = Path::new("/work/tree");
        let error = target_env(None, Some(OsStr::new("~nouser-fixture-zz/x")), home, cwd)
            .expect_err("a ~user that does not exist must not resolve");
        assert!(error.starts_with("shared cargo target:"), "{error}");
        // A caller's CARGO_TARGET_DIR is kept before the setting is read at all.
        assert!(target_env(
            Some(OsStr::new("/already/set")),
            Some(OsStr::new("~nouser-fixture-zz/x")),
            home,
            cwd
        )
        .unwrap()
        .is_empty());
    }
}
