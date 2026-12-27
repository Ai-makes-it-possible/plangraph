use pg_spawnd::record_file::read_json;
use pg_worker_core::{
    admission::{decide, shadow as placement_shadow, Choice, Request},
    lockfile,
};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    time::{Duration, SystemTime},
};

mod live;
mod managed;
pub(crate) use live::enrich_probe;
pub(crate) use managed::native_start_guard;

const USAGE: &str = "usage: pg-spawnd place --json --readings FILE [--log FILE]\n       pg-spawnd place --live --class writer|reviewer|research|session --hosts a,b,c --run-id RUN [--log FILE]\n       pg-spawnd place --refresh";
const ROUTE_LOG_BYTES: u64 = 4 * 1024 * 1024;

/// Replay placement from a supplied snapshot. This form never reads host state or reserves a slot.
/// With `--log FILE` the decision and its inputs are appended as one JSON line.
pub(crate) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    match args {
        [flag, rest @ ..] if flag == "--managed-target" => {
            return managed::target::execute(rest, out)
        }
        [flag] if flag == "--refresh" => return live::refresh(out),
        [flag, mode, rest @ ..] if flag == "--live" && mode == "--managed" => {
            return managed::execute(rest, out);
        }
        [flag, rest @ ..] if flag == "--live" => return live::execute(rest, out),
        [flag] if matches!(flag.as_str(), "--help" | "-h") => {
            return writeln!(out, "{USAGE}").map_err(|error| error.to_string());
        }
        _ => {}
    }
    let (json, readings, path, log) = match args {
        [json, readings, path] => (json, readings, path, None),
        [json, readings, path, flag, log] if flag == "--log" => (json, readings, path, Some(log)),
        _ => return Err(USAGE.into()),
    };
    if json != "--json" || readings != "--readings" {
        return Err(USAGE.into());
    }
    let value =
        read_json(Path::new(path)).map_err(|_| "missing or invalid placement readings file")?;
    let request = serde_json::from_value(value).map_err(|error| error.to_string())?;
    let choice = decide(&request)?;
    serde_json::to_writer(&mut *out, &choice).map_err(|error| error.to_string())?;
    writeln!(out).map_err(|error| error.to_string())?;
    if let Some(log) = log {
        if let Err(error) = log_decision(Path::new(log), &request, &choice) {
            eprintln!("{error}");
        }
    }
    Ok(())
}

/// When `placement-shadow/<role>.json` supplies a replay request, append to `decisions.jsonl` there.
pub(crate) fn observe_route(state: &Path, role: &str) {
    if let Err(error) = observe(state, role) {
        eprintln!("placement shadow: {error}");
    }
}

/// Use the same frozen fleet request as the feeder for a native route observation.
fn observe(state: &Path, role: &str) -> Result<(), String> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| "system clock predates epoch")?
        .as_secs();
    let request = placement_shadow::read(state, role, now, crate::worker_liveness::registry)?;
    if let Some(request) = request {
        let choice = decide(&request)?;
        log_route_decision(
            &state.join("placement-shadow/decisions.jsonl"),
            &request,
            &choice,
        )?;
    }
    Ok(())
}

/// Encode the decision once for both the route journal and explicit replay logs.
fn decision_line(request: &Request, choice: &Choice) -> String {
    let value = serde_json::json!({
        "now": request.now,
        "class": request.class,
        "decision": choice,
    });
    format!("{value}\n")
}

/// Retain the current route journal and one previous segment under the same lock.
fn log_route_decision(path: &Path, request: &Request, choice: &Choice) -> Result<(), String> {
    let line = decision_line(request, choice);
    let line_bytes = line.len() as u64;
    if line_bytes > ROUTE_LOG_BYTES {
        return Err("placement decision exceeds route log limit".into());
    }
    let regular = crate::health_report_rows::regular;
    let _guard = lockfile::lock_private(&path.with_extension("lock"), Duration::from_secs(1))
        .map_err(|error| format!("cannot lock placement log: {error}"))?;
    regular(path, false).map_err(|error| error.to_string())?;
    match fs::metadata(path) {
        Ok(metadata) if metadata.len().saturating_add(line_bytes) > ROUTE_LOG_BYTES => {
            let previous = path.with_extension("jsonl.1");
            regular(&previous, false).map_err(|error| error.to_string())?;
            fs::rename(path, previous).map_err(|error| error.to_string())?;
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    append_decision(path, &line)
}

/// Append an explicit replay log at the caller's chosen path.
fn log_decision(path: &Path, request: &Request, choice: &Choice) -> Result<(), String> {
    append_decision(path, &decision_line(request, choice))
}

/// Append a complete private decision line to a regular file.
fn append_decision(path: &Path, line: &str) -> Result<(), String> {
    crate::health_report_rows::regular(path, false).map_err(|_| "cannot open the placement log")?;
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .map_err(|_| "cannot open the placement log")?
        .write_all(line.as_bytes())
        .map_err(|_| "cannot write the placement log".into())
}

/// A full automatic route log replaces its previous segment and starts with the new decision.
#[cfg(test)]
#[test]
fn automatic_route_log_rotates_at_its_limit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("decisions.jsonl");
    let previous = path.with_extension("jsonl.1");
    fs::write(&previous, "older").unwrap();
    fs::File::create(&path)
        .unwrap()
        .set_len(ROUTE_LOG_BYTES)
        .unwrap();
    let request: Request = serde_json::from_value(serde_json::json!({
        "now":1000, "class":"writer", "demand":{"mem_mb":1024,"cores":1.0}, "hosts":[]
    }))
    .unwrap();
    let choice = decide(&request).unwrap();
    log_route_decision(&path, &request, &choice).unwrap();
    assert_eq!(fs::metadata(previous).unwrap().len(), ROUTE_LOG_BYTES);
    let log = fs::read_to_string(path).unwrap();
    assert_eq!(log.lines().count(), 1);
    let row: serde_json::Value = serde_json::from_str(&log).unwrap();
    assert_eq!(row["decision"]["reason"], "queue: no host admits");
}

/// Keep a second route decision when the first route temporarily holds the journal lock.
#[cfg(test)]
#[test]
fn automatic_route_log_waits_for_a_concurrent_append() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("decisions.jsonl");
    let request: Request = serde_json::from_value(serde_json::json!({
        "now":1000, "class":"writer", "demand":{"mem_mb":1024,"cores":1.0}, "hosts":[]
    }))
    .unwrap();
    let choice = decide(&request).unwrap();
    let guard = lockfile::lock_private(&path.with_extension("lock"), Duration::ZERO).unwrap();
    append_decision(&path, &decision_line(&request, &choice)).unwrap();

    std::thread::scope(|scope| {
        let (started, waiting) = std::sync::mpsc::channel();
        let (done, result) = std::sync::mpsc::channel();
        let (path, request, choice) = (&path, &request, &choice);
        scope.spawn(move || {
            started.send(()).unwrap();
            done.send(log_route_decision(path, request, choice))
                .unwrap();
        });
        waiting.recv().unwrap();
        let early = result.recv_timeout(Duration::from_millis(80));
        drop(guard);
        assert_eq!(early, Err(std::sync::mpsc::RecvTimeoutError::Timeout));
        result.recv().unwrap().unwrap();
    });
    assert_eq!(fs::read_to_string(path).unwrap().lines().count(), 2);
}
