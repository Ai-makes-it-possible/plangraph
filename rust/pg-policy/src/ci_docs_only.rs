//! Run the required docs-only verdict using the comparison base's policy.
use std::path::Path;

/// Read pinned event coordinates and the actual job rollup from the workflow.
pub(super) fn run(args: &[String]) -> i32 {
    match check(args) {
        Ok(head) => {
            println!("ci-gate: docs-only checks passed for {head}");
            0
        }
        Err(message) => {
            eprintln!("ci-gate: {message}");
            1
        }
    }
}

/// Delegate to the same rules used by the legacy CLI gate.
fn check(args: &[String]) -> Result<&str, String> {
    let [event, base, head, needs] = args else {
        return Err("usage: pg-policy --docs-only-gate EVENT BASE HEAD NEEDS_JSON".into());
    };
    let needs = serde_json::from_str(needs).map_err(|_| "bad needs json")?;
    pg_worker_core::ci_docs_only::verdict(Path::new("."), &needs, event, base, head)?;
    Ok(head)
}
