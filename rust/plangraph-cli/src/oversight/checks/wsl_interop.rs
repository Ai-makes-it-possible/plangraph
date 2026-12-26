//! Report when the local WSL kernel cannot dispatch Windows executables.
use super::{Context, Observation, Severity, Signal};
use crate::setup::wsl_interop::{self, Status};

pub(super) const ID: &str = "host.wsl-interop";

/// Read the live handler that setup checks.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    Ok(observation(ctx.host, wsl_interop::current()))
}

/// Keep the finding open until the handler can actually be read back.
fn observation(host: &str, status: Status) -> Observation {
    let signals = status
        .diagnostic(host)
        .map(|line| Signal::new("WSLInterop", Severity::Warn, &line))
        .into_iter()
        .collect();
    Observation {
        signals,
        data: serde_json::Value::Null,
        complete: status != Status::Unreadable,
        blind: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each fault produces one actionable finding, and a good reading can clear it.
    #[test]
    fn wsl_interop_oversight_reports_one_actionable_finding() {
        let host = "fixture-host";
        for (status, complete) in [
            (Status::Missing, true),
            (Status::Wrong, true),
            (Status::Unreadable, false),
        ] {
            let row = observation(host, status);
            assert_eq!(row.complete, complete);
            assert_eq!(row.signals.len(), 1);
            assert_eq!(row.signals[0].summary, status.diagnostic(host).unwrap());
        }
        for status in [Status::NotNeeded, Status::Good] {
            let row = observation(host, status);
            assert!(row.complete && row.signals.is_empty());
        }
    }
}
