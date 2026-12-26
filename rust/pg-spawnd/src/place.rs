use pg_spawnd::record_file::read_json;
use pg_worker_core::admission::{decide, shadow as placement_shadow, Choice, Request};
use std::{fs::OpenOptions, io::Write, path::Path, time::SystemTime};

mod live;
pub(crate) use live::enrich_probe;

const USAGE: &str = "usage: pg-spawnd place --json --readings FILE [--log FILE]\n       pg-spawnd place --live --class writer|reviewer|research|session --hosts a,b,c --run-id RUN [--log FILE]\n       pg-spawnd place --refresh";

/// Replay placement from a supplied snapshot. This form never reads host state or reserves a slot.
/// With `--log FILE` the decision and its inputs are appended as one JSON line.
pub(crate) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    match args {
        [flag] if flag == "--refresh" => return live::refresh(out),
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
        log_decision(
            &state.join("placement-shadow/decisions.jsonl"),
            &request,
            &choice,
        )?;
    }
    Ok(())
}

fn log_decision(path: &Path, request: &Request, choice: &Choice) -> Result<(), String> {
    let line = serde_json::json!({
        "now": request.now,
        "class": request.class,
        "decision": choice,
    });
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
        .write_all(format!("{line}\n").as_bytes())
        .map_err(|_| "cannot write the placement log".into())
}
