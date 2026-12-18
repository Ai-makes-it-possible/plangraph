//! Report feeder kill-switch and quota holds without current ownership evidence.
use super::Context;
use crate::oversight::finding::{Severity, Signal};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
struct Owner {
    owner: String,
    lift: String,
    deadline: String,
}

/// Report holds without current ownership evidence.
pub(super) fn holds(ctx: &Context<'_>) -> Result<Vec<Signal>, String> {
    let config = ctx.home.join(".config/plangraph");
    let state = super::super::operational::sources::spawn_state(ctx, None);
    let now = chrono::DateTime::from_timestamp(ctx.now, 0);
    let mut signals = Vec::new();
    for (marker, location) in [("feeder.off", config), ("quota-pause", state)] {
        let Some(meta) = ctx.probe.stat(&location.join(marker))? else {
            continue;
        };
        let age = ctx.now.saturating_sub(meta.modified).max(0);
        let owner = ctx
            .probe
            .read_file(&location.join(format!("{marker}.owner")))?;
        let valid_owner = owner
            .as_deref()
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(|text| toml::from_str::<Owner>(text).ok())
            .is_some_and(|owner| {
                !owner.owner.trim().is_empty()
                    && !owner.lift.trim().is_empty()
                    && chrono::DateTime::parse_from_rfc3339(&owner.deadline)
                        .is_ok_and(|deadline| now.is_some_and(|now| deadline > now))
            });
        if !valid_owner || age > ctx.check.limit {
            let mut signal = Signal::new(
                marker,
                Severity::Warn,
                &format!("{marker} lacks valid ownership or has exceeded its age limit"),
            );
            signal.key = Some(format!("hold.unowned:{marker}:{}", ctx.host));
            signal.evidence = json!({"age_seconds": age, "owner_record_valid": valid_owner});
            signals.push(signal);
        }
    }
    Ok(signals)
}
