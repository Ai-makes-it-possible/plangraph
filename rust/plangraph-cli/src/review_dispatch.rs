//! Dispatch review seats and read their authoritative run records.
use super::{
    completion, no_verdict, outcome::evaluate_seat_record, requires_distinct_families,
    spawner_command, ReviewArgs, SeatOutcome, SeatVerdict,
};
use crate::review_git::ResolvedRange;
use pg_worker_core::run::record::run_dir;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn extract_records(raw: &Value) -> Result<Vec<Value>, String> {
    if let Some(arr) = raw.as_array() {
        return Ok(arr.clone());
    }
    if let Some(arr) = raw.get("runs").and_then(Value::as_array) {
        return Ok(arr.clone());
    }
    if let Some(arr) = raw.get("seats").and_then(Value::as_array) {
        return Ok(arr.clone());
    }
    if raw.is_object() {
        return Ok(vec![raw.clone()]);
    }
    Err("spawner spawn JSON was neither an object nor a list".to_owned())
}

fn load_authoritative_record(rec: Value, state_dir: Option<&Path>) -> (Value, Option<PathBuf>) {
    let run_id = rec["run_id"].as_str().unwrap_or("").to_owned();
    let run_dir = state_dir.and_then(|state| run_dir(state, &run_id).ok());
    let on_disk = run_dir
        .as_ref()
        .map(|d| d.join("record.json"))
        .filter(|p| p.is_file())
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Value>(&s).ok());
    (on_disk.unwrap_or(rec), run_dir)
}

/// Spawn a review slot or its one pinned replacement.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_one_seat(
    range: &ResolvedRange,
    state_dir: Option<&Path>,
    work_dir: &Path,
    slot: usize,
    total: usize,
    expected_head: &str,
    card: &Value,
    prompt: &str,
    families: &[String],
    paths: &[String],
    args: &ReviewArgs,
    alternate: Option<&str>,
    native: bool,
) -> Result<Vec<SeatOutcome>, String> {
    let card_path = work_dir.join(format!("card-{slot}.json"));
    let prompt_path = work_dir.join(format!("prompt-{slot}.txt"));
    fs::write(
        &card_path,
        serde_json::to_string_pretty(card).map_err(|e| format!("serialize card: {e}"))?,
    )
    .map_err(|e| format!("write {}: {e}", card_path.display()))?;
    fs::write(&prompt_path, prompt).map_err(|e| format!("write {}: {e}", prompt_path.display()))?;

    let raw = if native {
        pg_worker_core::review_split::dispatch_review_seats(
            card,
            prompt,
            families,
            args.wait_s,
            args.dry_run,
            alternate,
            args.seats && alternate.is_none(),
        )?
    } else {
        spawn_legacy_seat(
            range,
            state_dir,
            &card_path,
            &prompt_path,
            card,
            families,
            args,
            alternate,
        )?
    };
    if native
        && !args.dry_run
        && (raw["incomplete"] == true || raw["joined_review_required"] == true)
    {
        return Err(format!(
            "native review seat group {} requires complete joined evidence",
            raw["seat_group"].as_str().unwrap_or("unknown")
        ));
    }
    let records = extract_records(&raw)?;
    evaluate_seats(
        records,
        state_dir,
        slot,
        total,
        expected_head,
        paths,
        args,
        alternate,
    )
}

/// Send a non-Muse seat through the existing fleet placement command.
#[allow(clippy::too_many_arguments)]
fn spawn_legacy_seat(
    range: &ResolvedRange,
    state_dir: Option<&Path>,
    card_path: &Path,
    prompt_path: &Path,
    card: &Value,
    families: &[String],
    args: &ReviewArgs,
    alternate: Option<&str>,
) -> Result<Value, String> {
    let mut cmd = spawner_command(&range.source_root);
    if let Some(st) = state_dir {
        cmd.arg("--state").arg(st);
    }
    cmd.current_dir(&range.source_root);
    cmd.args(["spawn", "--card", &format!("@{}", card_path.display())]);
    cmd.args(["--role", "review"]);
    for fam in families {
        cmd.args(["--exclude-family", fam]);
    }
    cmd.args(["--prompt-file", &prompt_path.display().to_string()]);
    // A workspace review names no cwd: an explicit checkout would pin the seat to this host.
    if card["review_workspace"] != true {
        cmd.args(["--cwd", &range.repo_root.display().to_string()]);
    }
    cmd.args(["--wait", &args.wait_s.to_string()]);
    if args.dry_run {
        cmd.arg("--dry-run");
    }
    if let Some(leg) = alternate {
        cmd.args(["--leg", leg, "--leg-only"]);
    } else if args.seats {
        cmd.arg("--seats");
    }
    cmd.arg("--json");

    let out = cmd
        .output()
        .map_err(|e| format!("failed to run spawner spawn: {e}"))?;
    serde_json::from_slice(&out.stdout).map_err(|e| {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        format!("spawner spawn returned non-JSON ({e}): stderr={stderr} stdout={stdout}")
    })
}

/// Evaluate receipts from either supervisor against the same review criteria.
#[allow(clippy::too_many_arguments)]
fn evaluate_seats(
    records: Vec<Value>,
    state_dir: Option<&Path>,
    slot: usize,
    total: usize,
    expected_head: &str,
    paths: &[String],
    args: &ReviewArgs,
    alternate: Option<&str>,
) -> Result<Vec<SeatOutcome>, String> {
    let outcomes: Vec<SeatOutcome> = records
        .into_iter()
        .map(|rec| {
            let (record, run_dir) = load_authoritative_record(rec, state_dir);
            let seat = evaluate_seat_record(
                slot,
                total,
                expected_head,
                paths,
                &record,
                run_dir.as_deref(),
            );
            if !args.dry_run {
                if let Some(state) = state_dir {
                    no_verdict::book(state, &seat, &record);
                }
            }
            if !args.dry_run && seat.verdict == Some(SeatVerdict::Pending) {
                let state = state_dir.ok_or("review state directory unavailable")?;
                let (path, expected_end) =
                    completion::defer(state, expected_head, &seat.run_id, &record)?;
                println!(
                    "PENDING run={} expected_end={} review_file={}",
                    seat.run_id,
                    expected_end,
                    path.display()
                );
            }
            Ok(seat)
        })
        .collect::<Result<_, String>>()?;
    if requires_distinct_families(args.seats, alternate)
        && outcomes
            .iter()
            .filter(|seat| !seat.family.is_empty() && seat.family != "unknown")
            .map(|seat| seat.family.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            < 2
    {
        return Err(format!("SEAT {slot}/{total} verdict=MISSING second family"));
    }
    Ok(outcomes)
}
