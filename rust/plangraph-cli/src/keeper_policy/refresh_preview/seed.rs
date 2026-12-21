//! Recover candidate cursor seeds from committed automatic-close evidence.
use super::{Result, Session};
use gix::ObjectId;
use serde_json::Value;
use std::collections::BTreeSet;

/// Read verified merge-close proofs from the Keeper's committed store.
pub(super) fn recorded_merges(session: &Session<'_>) -> Result<BTreeSet<ObjectId>> {
    let py = session.py;
    let yes = py.module("builtins")?.attr("True")?;
    let committed = session
        .server
        .attr("read_store")?
        .call(&[], &[("defer_audit", &yes)])?;
    py.with(&committed, |store| {
        let query = py.text(
            "SELECT COALESCE(jsonb_agg(ref::jsonb), '[]'::jsonb)::text AS proofs
             FROM (SELECT ref FROM evidence
                   WHERE kind='commit' AND verified=1 AND ref::jsonb->>'source'='merge-close'
                   ORDER BY id DESC LIMIT 256) recorded",
        )?;
        let row = store
            .attr("conn")?
            .method("execute", &[&query])?
            .method("fetchone", &[])?;
        let text = py.decode(&row.method("__getitem__", &[&py.text("proofs")?])?)?;
        let records: Vec<Value> =
            serde_json::from_str(&text).map_err(|_| "invalid Keeper merge-close evidence")?;
        Ok(records
            .iter()
            .flat_map(|record| record["prs"].as_array().into_iter().flatten())
            .filter_map(|proof| proof["merge_sha"].as_str())
            .filter_map(|sha| ObjectId::from_hex(sha.as_bytes()).ok())
            .collect())
    })
}
