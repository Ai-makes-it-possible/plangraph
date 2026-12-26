//! Refusals the daemon records before it starts a run.
use super::save;
use crate::{errors::ToolError, placement::Args};
use pg_worker_core::run::record::Status;
use serde_json::{json, Value};
use std::path::Path;

/// Refuse a new run on a keeper host that takes none now. The launches that go through the
/// Python admission ask there; a run the daemon starts itself asks here.
pub(super) fn keeper_gate(
    state: &Path,
    host: &str,
    role: &Value,
    args: &Args,
) -> Result<(), ToolError> {
    if args.get("dry_run") == Some(&json!(true)) {
        return Ok(());
    }
    let proc = Path::new("/proc");
    let reason = crate::host_tools::keeper_load(proc, Some(state)).unwrap_or_else(|reason| reason);
    if reason.is_empty() {
        return Ok(());
    }
    let error = ToolError::Refused {
        kind: crate::errors::RefusalKind::Spawn,
        message: reason,
        legs: vec![],
    };
    record_validation_error(state, host, role.clone(), &error)?;
    Err(error)
}

/// Keep a record of a refusal that no run will carry.
pub(super) fn record_validation_error(
    state: &Path,
    host: &str,
    role: Value,
    error: &ToolError,
) -> Result<(), ToolError> {
    let (name, message, code, status) = match error {
        ToolError::Key(key) => ("KeyError", format!("'{key}'"), 1, Status::Failed),
        ToolError::Refused {
            kind: crate::errors::RefusalKind::Parameter,
            message,
            ..
        } => ("ParameterRefused", message.clone(), 2, Status::Refused),
        // An empty review diff and a loaded keeper; other spawn refusals have their own records.
        ToolError::Refused {
            kind: crate::errors::RefusalKind::Spawn,
            message,
            ..
        } if message.starts_with("empty_diff:") || message.starts_with("keeper_load") => {
            ("SpawnRefused", message.clone(), 2, Status::Refused)
        }
        _ => return Ok(()),
    };
    let mut record = json!({"role":role,"refusal":name,"error":message,"exit_code":code,"legs":[],"evidence":[]});
    if name == "SpawnRefused" {
        record["reason"] = json!(message.split(':').next());
    }
    save(state, host, record, status)?;
    Ok(())
}
