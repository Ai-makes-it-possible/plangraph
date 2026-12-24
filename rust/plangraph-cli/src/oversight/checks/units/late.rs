//! The late-timer finding, and what keeps a timer off.
use super::{trigger, Properties, Unit, MANIFEST};
use crate::deploy_manifest::Manifest;
use crate::oversight::checks::Context;
use crate::oversight::config::Check;
use crate::oversight::finding::{one_line, Severity, Signal};
use serde_json::json;

/// Unit file states in which systemd still starts an expected timer.
fn starts_on_its_own(state: &str) -> bool {
    matches!(
        state,
        "enabled" | "enabled-runtime" | "linked" | "linked-runtime"
    )
}

/// Report a timer that missed its configured cadence.
pub(in crate::oversight::checks) fn late(
    check: &Check,
    host: &str,
    unit: &Unit,
    snapshot: &Properties,
    now: i64,
) -> Result<Vec<Signal>, String> {
    let period = unit
        .period
        .ok_or("timer period missing from oversight configuration")?;
    let enabled = snapshot
        .get("UnitFileState")
        .ok_or("timer has no UnitFileState")?;
    let disabled = unit.expected && !starts_on_its_own(enabled);
    let last = trigger(snapshot.get("LastTriggerUSec").map_or("", String::as_str))?;
    let late = (unit.expected || enabled.starts_with("enabled"))
        && last.is_none_or(|last| now.saturating_sub(last) > check.limit.saturating_mul(period));
    if !disabled && !late {
        return Ok(Vec::new());
    }
    let mut signal = Signal::new(
        &unit.name,
        Severity::Warn,
        &format!("{} is disabled or has not triggered on schedule", unit.name),
    );
    signal.key = Some(format!("timer.late:{}:{host}", unit.key()));
    signal.evidence = json!({"unit": unit.name, "last_trigger": last, "enabled_state": enabled, "period_seconds": period});
    Ok(vec![signal])
}

/// Name in the finding of a timer that does not run the marker or hold that keeps it off.
pub(super) fn name_reason(
    ctx: &Context<'_>,
    unit: &Unit,
    snapshot: &Properties,
    mut signals: Vec<Signal>,
) -> Result<Vec<Signal>, String> {
    let state = snapshot.get("UnitFileState").map_or("", String::as_str);
    let off = !starts_on_its_own(state)
        || snapshot
            .get("ActiveState")
            .is_some_and(|active| active == "inactive" || active == "failed");
    if !off {
        return Ok(signals);
    }
    for signal in &mut signals {
        let reason = off_reason(ctx, &unit.name, state)?;
        signal.summary = one_line(&format!("{}: {reason}", signal.summary), 200);
        signal.evidence["reason"] = json!(reason);
    }
    Ok(signals)
}

/// What systemd and host sync record about a timer that is off.
fn off_reason(ctx: &Context<'_>, timer: &str, state: &str) -> Result<String, String> {
    if matches!(state, "masked" | "masked-runtime") {
        return Ok("it is masked".into());
    }
    let manifest = Manifest::parse(MANIFEST)?;
    let markers = manifest
        .unit
        .iter()
        .filter(|family| family.files.iter().any(|file| file == timer))
        .filter_map(|family| family.hold_file.as_deref());
    for marker in markers {
        let path = ctx.home.join(".config/plangraph").join(marker);
        if ctx.probe.stat(&path)?.is_some() {
            return Ok(format!("the marker {marker} holds it"));
        }
    }
    let record = crate::host_sync::release::hold_record(ctx.home, timer);
    if ctx.probe.stat(&record)?.is_some() {
        return Ok("a host-sync hold record holds it".into());
    }
    Ok("no reason is recorded".into())
}
