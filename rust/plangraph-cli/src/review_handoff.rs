//! Publish protected review output and collect it against an attended seat manifest.
use pg_worker_core::{
    review_run::read_live_log,
    review_split::{
        has_files_read, key_tail, parse_test_gaming_text, unquoted_lines, SeatVerdict, TestGaming,
    },
    review_text::{answer_verdict, render_review},
    run::record::{run_dir, valid_run_id},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    path: PathBuf,
    bytes: usize,
    sha256: String,
    run_id: String,
    head: String,
    verdict: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Seat {
    id: String,
    path: PathBuf,
    receipt: Option<Receipt>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    head: String,
    seats: Vec<Seat>,
}

/// Dispatch the attended publisher or collector without affecting ordinary review outcomes.
pub(crate) fn run(command: &str, args: &[String]) -> i32 {
    let result = match (command, args) {
        ("publish-seat", [state_flag, state, run_flag, run, head_flag, head, out_flag, out])
            if state_flag == "--state"
                && run_flag == "--run-id"
                && head_flag == "--head"
                && out_flag == "--out" =>
        {
            publish(Path::new(state), run, head, Path::new(out)).map(|receipt| (0, json!(receipt)))
        }
        ("collect-fix", [manifest_flag, manifest, out_flag, out])
            if manifest_flag == "--manifest" && out_flag == "--out" =>
        {
            collect(Path::new(manifest), Path::new(out))
        }
        _ => Err(format!(
            "invalid {command} arguments\n{}",
            crate::review::usage()
        )),
    };
    match result {
        Ok((code, value)) => {
            println!("{value}");
            code
        }
        Err(error) => {
            eprintln!("plangraph review {command}: {error}");
            2
        }
    }
}

/// Reject abbreviated or redacted candidate identities before reading evidence.
fn valid_head(head: &str) -> bool {
    head.len() == 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Check the candidate echo, final decision and passing seat requirements.
fn decision(record: &Value, text: &str, head: &str) -> Result<SeatVerdict> {
    let mut heads = unquoted_lines(text)
        .filter_map(|line| key_tail(line, "HEAD"))
        .map(|value| value.trim().trim_end_matches(['*', '_', '`']).trim_end());
    if !heads
        .next()
        .is_some_and(|seen| seen.eq_ignore_ascii_case(head))
        || heads.any(|seen| !seen.eq_ignore_ascii_case(head))
    {
        return Err("review answer has no exact HEAD".into());
    }
    let last = unquoted_lines(text)
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .last();
    let verdict = answer_verdict(record, text);
    match (last, verdict) {
        (Some("VERDICT: ACCEPT" | "VERDICT: PASS"), Some(SeatVerdict::Pass))
            if has_files_read(text) && parse_test_gaming_text(text) == TestGaming::No =>
        {
            Ok(SeatVerdict::Pass)
        }
        (
            Some("VERDICT: REQUEST_CHANGES" | "VERDICT: REJECT"),
            Some(SeatVerdict::RequestChanges),
        ) => Ok(SeatVerdict::RequestChanges),
        _ => Err("review answer has no qualifying final verdict".into()),
    }
}

/// Resolve an existing parent without following a replacement at the destination.
fn target(path: &Path) -> Result<PathBuf> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = parent
        .canonicalize()
        .map_err(|error| format!("{}: {error}", parent.display()))?;
    let name = path.file_name().ok_or("missing destination name")?;
    Ok(parent.join(name))
}

/// Read protected UTF-8 evidence once per verification, using the review reader's size limit.
fn read(path: &Path) -> Result<String> {
    let canonical = path
        .canonicalize()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if canonical != path {
        return Err(format!(
            "{}: expected a canonical artifact path",
            path.display()
        ));
    }
    read_live_log(path)
        .map_err(|error| format!("{}: {error}", path.display()))?
        .ok_or_else(|| format!("{}: no readable regular artifact", path.display()))
}

/// Bind the artifact to its saved run and read back the published bytes under the target lock.
fn publish(state: &Path, id: &str, head: &str, output: &Path) -> Result<Receipt> {
    if !valid_head(head) {
        return Err("expected a full candidate SHA".into());
    }
    let state = state.canonicalize().map_err(|error| error.to_string())?;
    let dir = run_dir(&state, id).map_err(|error| error.to_string())?;
    let record_path = dir.join("record.json");
    let log_path = dir.join("live.log");
    let record: Value =
        serde_json::from_str(&read(&record_path)?).map_err(|error| error.to_string())?;
    if record["run_id"] != id
        || record["role"] != "review"
        || record["status"] != "completed"
        || !record["ended"].is_number()
        || !record["head_sha"]
            .as_str()
            .is_some_and(|seen| seen.eq_ignore_ascii_case(head))
    {
        return Err(format!("{id}: expected a completed review of {head}"));
    }
    let log = read(&log_path)?;
    let text =
        render_review(&record, &log).ok_or_else(|| format!("{id}: final answer unavailable"))?;
    let verdict = decision(&record, &text, head)?;
    if record["exit_code"] != 0
        && !(record["exit_code"] == 1 && verdict == SeatVerdict::RequestChanges)
    {
        return Err(format!(
            "{id}: review exit status does not support its verdict"
        ));
    }
    let text = format!("RUN ID: {id}\n{}\n", text.trim_end());
    let path = target(output)?;
    if path == record_path || path == log_path {
        return Err("seat output overlaps its source record".into());
    }
    let _lock = crate::atomic::lock(&path).map_err(|error| error.to_string())?;
    crate::atomic::write(&path, text.as_bytes()).map_err(|error| error.to_string())?;
    let published = read(&path)?;
    if published != text {
        return Err("seat publication readback changed".into());
    }
    Ok(Receipt {
        path,
        bytes: published.len(),
        sha256: format!("{:x}", Sha256::digest(published.as_bytes())),
        run_id: id.into(),
        head: head.into(),
        verdict: verdict.as_str().into(),
    })
}

/// Verify identity and decision from the same read and return those bytes for the brief.
fn verify(seat: &Seat, head: &str) -> Result<(SeatVerdict, String)> {
    let receipt = seat.receipt.as_ref().ok_or("missing seat receipt")?;
    if receipt.path != seat.path
        || !receipt.head.eq_ignore_ascii_case(head)
        || !valid_run_id(&receipt.run_id)
    {
        return Err("seat receipt path, head, or run ID differs from the request".into());
    }
    let text = read(&seat.path)?;
    if text.len() != receipt.bytes
        || format!("{:x}", Sha256::digest(text.as_bytes())) != receipt.sha256
    {
        return Err("seat byte count or digest mismatch".into());
    }
    let expected = format!("RUN ID: {}", receipt.run_id);
    if text.lines().next() != Some(expected.as_str()) {
        return Err("seat artifact run ID mismatch".into());
    }
    let verdict = decision(&Value::Null, &text, head)?;
    if verdict.as_str() != receipt.verdict {
        return Err("seat artifact verdict mismatch".into());
    }
    Ok((verdict, text))
}

/// Collect all valid slots in request order, publishing only a complete fix brief.
fn collect(manifest: &Path, output: &Path) -> Result<(i32, Value)> {
    let manifest_path = target(manifest)?;
    let manifest: Manifest =
        serde_json::from_str(&read(&manifest_path)?).map_err(|error| error.to_string())?;
    let output = target(output)?;
    let mut ids = BTreeSet::new();
    let mut paths = BTreeSet::new();
    let mut runs = BTreeSet::new();
    if !valid_head(&manifest.head)
        || manifest.seats.is_empty()
        || output == manifest_path
        || manifest.seats.iter().any(|seat| {
            seat.id.is_empty()
                || !seat
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
                || !ids.insert(&seat.id)
                || !seat.path.is_absolute()
                || seat.path == output
                || seat.path == manifest_path
                || !paths.insert(&seat.path)
                || seat
                    .receipt
                    .as_ref()
                    .is_some_and(|receipt| !runs.insert(&receipt.run_id))
        })
    {
        return Err(
            "manifest requires a full head and distinct seat IDs, paths, and run IDs".into(),
        );
    }
    let mut failed = Vec::new();
    let mut needs_fix = false;
    let mut brief = format!("# Attended fix brief\n\nHEAD: {}\n", manifest.head);
    for seat in &manifest.seats {
        match verify(seat, &manifest.head) {
            Ok((verdict, text)) => {
                use std::fmt::Write;
                needs_fix |= verdict == SeatVerdict::RequestChanges;
                let _ = write!(brief, "\n## Seat {}\n\n{text}", seat.id);
            }
            Err(error) => {
                failed.push(&seat.id);
                eprintln!("seat {}: {error}", seat.id);
            }
        }
    }
    if !failed.is_empty() {
        return Ok((1, json!({"failed": failed})));
    }
    if needs_fix {
        let _lock = crate::atomic::lock(&output).map_err(|error| error.to_string())?;
        crate::atomic::write(&output, brief.as_bytes()).map_err(|error| error.to_string())?;
        return Ok((0, json!({"verdict": "REQUEST_CHANGES", "path": output})));
    }
    Ok((0, json!({"verdict": "PASS"})))
}
