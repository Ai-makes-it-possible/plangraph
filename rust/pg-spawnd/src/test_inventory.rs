//! `pg-spawnd test-inventory`: read one Rust source from stdin and print the sorted JSON array of
//! the module-qualified names of its test functions. The reader is
//! `pg_worker_core::rust_test_inventory`, shared with the parity and test-loss checks.
//! Read-only; the commit gate owns the Git history and the test-difference policy.
use std::io::{Read, Write};

pub(crate) fn execute(
    args: &[String],
    mut input: impl Read,
    out: &mut dyn Write,
) -> Result<(), String> {
    if !args.is_empty() {
        return Err("usage: pg-spawnd test-inventory < SOURCE.rs".into());
    }
    let mut source = String::new();
    input
        .read_to_string(&mut source)
        .map_err(|e| format!("test-inventory: cannot read stdin: {e}"))?;
    let names = pg_worker_core::rust_test_inventory::names(&source)
        .map_err(|e| format!("test-inventory: {e}"))?;
    let json = serde_json::to_string(&names).map_err(|e| e.to_string())?;
    writeln!(out, "{json}").map_err(|_| "test-inventory: output failed".into())
}
