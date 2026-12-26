//! Keep release notices in Keeper's existing audit trail until the sender confirms acceptance.
use super::{query, refused, transaction, Claim, Object, Python, Result};
use serde::Deserialize;
use serde_json::{json, Value};

const ACTION: &str = "claim_watchdog_notice";
const PENDING_KEY: &str = "claim_watchdog_notice";
const ACCEPTED_PREFIX: &str = "claim_watchdog_notice/";
const RETRY_SECONDS: i64 = 24 * 3600;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Request {
    PendingAfter(i64),
    Accepted(i64),
}

/// Record the same alert payload the watchdog client sends, in the release transaction.
pub(super) fn record_release<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    now: &Object<'py>,
    claim: &Claim,
    last_work: i64,
    idle: i64,
) -> Result<()> {
    let notice = json!({
        "key":claim.key,"epoch":claim.epoch,"holder":claim.claimed_by,
        "last_work":last_work,"idle_hours":idle as f64 / 3600.,
        "action":"released","alert":true
    });
    store
        .method(
            "_audit",
            &[
                principal,
                &py.text(ACTION)?,
                &py.text(PENDING_KEY)?,
                &py.module("builtins")?.attr("True")?,
                &py.text("pending")?,
                &py.text(&notice.to_string())?,
                now,
            ],
        )
        .map(drop)
}

/// List unexpired notices with alerts enabled, or acknowledge one accepted by all recipients.
pub(super) fn handle<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    request: Request,
    trusted: bool,
    alerts: bool,
) -> Result<Option<Object<'py>>> {
    match request {
        Request::PendingAfter(after) if after >= 0 => {
            if !trusted || !alerts {
                return py.json(&json!({"pending":[]})).map(Some);
            }
            let (_, clock) = super::current_time(py, store)?;
            let cutoff = store.method("_iso", &[&py.json(&(clock - RETRY_SECONDS))?])?;
            let cursor = query(
                py,
                store,
                "SELECT p.id,p.msg FROM audit_log p
                 WHERE p.key=? AND p.action=? AND p.id>? AND p.ts>?
                   AND NOT EXISTS (SELECT 1 FROM audit_log a
                       WHERE a.key=(? || CAST(p.id AS TEXT)) AND a.action=p.action)
                 ORDER BY p.id LIMIT 50",
                &[
                    &py.text(PENDING_KEY)?,
                    &py.text(ACTION)?,
                    &py.json(&after)?,
                    &cutoff,
                    &py.text(ACCEPTED_PREFIX)?,
                ],
            )?;
            let mut pending = Vec::new();
            loop {
                let row = cursor.method("fetchone", &[])?;
                if !row.truth()? {
                    break;
                }
                let id: i64 = row.method("__getitem__", &[&py.int(0)?])?.decode_json()?;
                let text = py.decode(&row.method("__getitem__", &[&py.int(1)?])?)?;
                let notice: Value = serde_json::from_str(&text)
                    .map_err(|_| "invalid pending claim watchdog notice")?;
                pending.push(json!({"id":id,"notice":notice}));
            }
            py.json(&json!({"pending":pending})).map(Some)
        }
        Request::Accepted(id) if id > 0 => {
            if !trusted {
                return refused(
                    py,
                    "forbidden",
                    "delivery requires the configured routing principal",
                );
            }
            let accepted = py.text(&format!("{ACCEPTED_PREFIX}{id}"))?;
            let action = py.text(ACTION)?;
            if transaction(py, store, || {
                if store
                    .attr("_check_principal")?
                    .call_preserving_error(&[principal], || Ok(()))?
                    .is_none()
                {
                    return Ok(None);
                }
                let missing_receipt = query(
                    py,
                    store,
                    "SELECT 1 FROM audit_log WHERE id=? AND key=? AND action=?
                     AND NOT EXISTS (SELECT 1 FROM audit_log WHERE key=? AND action=?)",
                    &[
                        &py.json(&id)?,
                        &py.text(PENDING_KEY)?,
                        &action,
                        &accepted,
                        &action,
                    ],
                )?
                .method("fetchone", &[])?;
                if missing_receipt.truth()? {
                    store.method(
                        "_audit",
                        &[
                            principal,
                            &action,
                            &accepted,
                            &py.module("builtins")?.attr("True")?,
                        ],
                    )?;
                }
                Ok(Some(()))
            })?
            .is_none()
            {
                return Ok(None);
            }
            py.json(&json!({"accepted":id})).map(Some)
        }
        _ => refused(py, "validation", "invalid claim notice cursor or identity"),
    }
}
