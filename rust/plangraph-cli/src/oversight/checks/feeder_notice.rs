//! Raise sustained feeder probe notices from the local feeder state.

use super::{Context, Observation, Severity, Signal};
use crate::feeder::notices::{History, FILE};
use serde_json::json;

pub(super) const ID: &str = "feeder.notice";

/// Consume the same counters written by live and recorded shadow ticks.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let path = ctx.home.join(".local/state/plangraph/feeder").join(FILE);
    let Some(bytes) = ctx.probe.read_file(&path)? else {
        return Ok(Observation {
            signals: vec![],
            data: json!({}),
            complete: false,
            blind: None,
        });
    };
    let history: History =
        serde_json::from_slice(&bytes).map_err(|_| "invalid feeder notice history")?;
    let mut signals = Vec::new();
    for (host, kinds) in &history {
        let host = crate::feeder::host_id(host);
        for (kind, notice) in kinds {
            if notice.overdue(ctx.now) {
                let subject = format!("{host}:{kind}");
                let mut signal = Signal::new(
                    &subject,
                    Severity::Warn,
                    &format!("{kind} has repeated for at least 24 hours on {host}"),
                );
                signal.evidence = json!({"path":format!("feeder/{FILE}"),"count":notice.count,"since":notice.since,"last_seen":notice.last_seen});
                signals.push(signal);
            }
        }
    }
    Ok(Observation {
        signals,
        data: json!({}),
        complete: true,
        blind: None,
    })
}
