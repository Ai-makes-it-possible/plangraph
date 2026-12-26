//! Translate telemetry environment checks into setup component rows.
use super::{super::fleet::row, Mode, Report};
use crate::host_sync::unit_env;
use std::path::Path;

/// Report every setting and keep the component failed if a required input is unavailable.
pub(super) fn telemetry(home: &Path, mode: Mode, name: &str, report: &mut Report) {
    match unit_env::telemetry::configure(home, mode) {
        Ok(settings) => {
            for (setting, status, code) in settings {
                row(report, name, setting, status, code);
            }
        }
        Err(_) => row(report, name, "environment", "unreadable-or-unwritable", 2),
    }
}
