//! Record each close whose installation watch failed afterwards, and report what stays open.
//!
//! The Keeper's own identity holds no right to file an incident or create the regression item,
//! so the pass writes the finding and its reason and leaves the filing to a session that holds
//! the right. The finding is one `install_fault` row per close.
use super::{installed, query, select, Object, Python, Result};
use crate::{keeper_install_fault as sql, keeper_policy::refresh_preview::release::closing};
use serde::Deserialize;
use serde_json::{json, Value};

/// A close made on an install proof that no fault row answers yet.
#[derive(Deserialize)]
struct Closed {
    key: String,
    close_seq: i64,
    proof: Value,
}

/// The finding stored for one close: the receipt that contradicts it, and the reason it waits.
pub(super) fn finding(key: &str, fault: &Value) -> Value {
    json!({
        "item": key,
        "repository": fault["repository"],
        "merge_commit": fault["merge_commit"],
        "receipt": fault,
        "plan_item": "ONE-PIPELINE-B6",
        "reason": sql::REASON,
        "open_work": "KEEPER-REVERT-FALSE-CLOSE",
    })
}

impl Python {
    /// Write one fault row for each close whose watch has failed since, then return the faults
    /// no open regression item answers, for the pass report.
    ///
    /// The closes are read on a committed reader; an item with no install proof (closed by hand,
    /// or without a watch) never appears. The row is one statement that skips an existing row,
    /// so a repeat or a crash leaves exactly one.
    pub(in crate::keeper_policy::refresh_preview) fn record_install_faults(
        &self,
        server: &Object<'_>,
    ) -> Result<Vec<Value>> {
        let stack = self.module("contextlib")?.method("ExitStack", &[])?;
        let owed = self.read_install(&stack, server, sql::CLOSED);
        stack.method("close", &[])?;
        let found: Vec<(Closed, Value)> = serde_json::from_value::<Vec<Closed>>(owed?)
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter_map(|closed| {
                let fault = closing::fault(&closed.key, &closed.proof)?;
                Some((closed, fault))
            })
            .collect();
        if !found.is_empty() {
            let store = server.attr("store")?;
            let timing = self.module("plangraph.keeper.timing")?;
            let lock = timing.method(
                "lock_scope",
                &[&server.attr("lock")?, &self.text("merge_close")?],
            )?;
            self.with(&lock, |_| {
                self.with(&store.method("_write", &[])?, |_| {
                    for (closed, fault) in &found {
                        let note = finding(&closed.key, fault).to_string();
                        query(
                            self,
                            &store,
                            sql::RECORD,
                            &[
                                &self.text(&closed.key)?,
                                &self.int(closed.close_seq as _)?,
                                &self.text(&note)?,
                                &self.text(&closed.key)?,
                                &self.int(closed.close_seq as _)?,
                            ],
                        )?;
                    }
                    Ok(())
                })
            })?;
        }
        let stack = self.module("contextlib")?.method("ExitStack", &[])?;
        let open = self.read_install(&stack, server, sql::UNANSWERED);
        stack.method("close", &[])?;
        Ok(open?.as_array().cloned().unwrap_or_default())
    }

    /// One JSON text column of a read on the committed reader; an empty list before the migration.
    fn read_install<'py>(
        &'py self,
        stack: &Object<'py>,
        server: &Object<'py>,
        statement: &str,
    ) -> Result<Value> {
        let Some(view) = self.open_merge_reader(stack, server)? else {
            return Err(self.exception_summary()?);
        };
        if !installed(self, &view)? {
            return Ok(json!([]));
        }
        select(self, &view, statement, &[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The finding carries the item, repository, merge commit and receipt, says why nothing is
    /// filed, and names the open reopen.
    #[test]
    fn finding_names_the_close_and_why_it_waits() {
        let fault = json!({
            "run": "run-a", "state": "failed", "reason": "host one failed boot",
            "repository": "owner/plangraph", "merge_commit": "c".repeat(40),
        });
        let note = finding("plangraph:A", &fault);
        assert_eq!(note["item"], "plangraph:A");
        assert_eq!(note["repository"], "owner/plangraph");
        assert_eq!(note["merge_commit"], json!("c".repeat(40)));
        assert_eq!(note["receipt"]["run"], "run-a");
        assert_eq!(note["plan_item"], "ONE-PIPELINE-B6");
        assert_eq!(note["open_work"], "KEEPER-REVERT-FALSE-CLOSE");
        let reason = note["reason"].as_str().unwrap();
        assert!(reason.contains("l1 or router"), "{reason}");
        assert!(reason.contains("store_create.py"), "{reason}");
    }
}
