//! Persist the classification inside Keeper's existing landed review write.
use super::super::batch::invoke;
use super::{get, installed, query, Object, Python, Raw, Result, POLICY};
use serde_json::{json, Value};

/// Record the prepared named-close classification alongside its legacy event.
pub(super) unsafe extern "C" fn named(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let store = payload.tuple_at(0)?;
        let original = payload.tuple_at(1)?;
        let classification: Value = payload.tuple_at(2)?.decode_json()?;
        let proof: Value = payload.tuple_at(3)?.decode_json()?;
        let Some(result) = original.forward_keywords_then(&args, kwargs, || Ok(()))? else {
            return Ok(None);
        };
        record(
            py,
            &store,
            &args.tuple_at(1)?,
            &args.tuple_at(7)?,
            &classification,
        )?;
        // The proof stays with the close it justified, in the same write transaction and after the
        // deployment row it is stored beside, for the pass that watches for faults. A failed
        // insert rolls the close back.
        if !proof.is_null() && installed(py, &store)? {
            query(
                py,
                &store,
                crate::keeper_install_fault::PROOF,
                &[
                    &py.text(&proof.to_string())?,
                    &get(py, &args.tuple_at(1)?, "key")?,
                ],
            )?;
        }
        Ok(Some(result))
    })
}

/// Project ordinary verified landed reviews after the original live and deployment gates pass.
pub(super) unsafe extern "C" fn ordinary(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(result) = original.forward_keywords_then(&args, kwargs, || Ok(()))? else {
            return Ok(None);
        };
        let store = args.tuple_at(0)?;
        if !store.attr_or_none(POLICY)?.truth()? && installed(py, &store)? {
            let classification = json!({
                "disposition":"unknown", "duties":[], "reason":"ordinary_landed_review"
            });
            record(
                py,
                &store,
                &args.tuple_at(2)?,
                &args.tuple_at(8)?,
                &classification,
            )?;
        }
        Ok(Some(result))
    })
}

/// Store the proof and the exact sequence emitted by the existing review transaction.
fn record<'py>(
    py: &'py Python,
    store: &Object<'py>,
    fresh: &Object<'py>,
    evidence: &Object<'py>,
    class: &Value,
) -> Result<()> {
    let key = get(py, fresh, "key")?;
    let epoch = get(py, fresh, "epoch")?;
    let proof: Value = evidence.tuple_at(1)?.decode_json()?;
    let proof = proof.get("prs").cloned().unwrap_or_else(|| {
        json!([{
            "head":proof["merged_head"],
            "decision":proof["id"]
        }])
    });
    query(
        py,
        store,
        r#"
            WITH close AS (
                INSERT INTO keeper_deployment (key, epoch, close_seq, disposition, landing, duties, reason)
                SELECT key, ?, seq, ?, ?::jsonb, ?::jsonb, ? FROM events
                WHERE key=? AND type='review_passed' ORDER BY seq DESC LIMIT 1
                RETURNING key, close_seq, disposition
            )
            INSERT INTO keeper_deployment_audit (key, event_seq, kind, detail)
            SELECT key, close_seq, 'classified', jsonb_build_object('disposition', disposition)
            FROM close"#,
        &[
            &epoch,
            &py.text(class["disposition"].as_str().ok_or("missing disposition")?)?,
            &py.text(&proof.to_string())?,
            &py.text(&class["duties"].to_string())?,
            &class["reason"]
                .as_str()
                .map(|value| py.text(value))
                .transpose()?
                .unwrap_or(py.module("builtins")?.attr("None")?),
            &key,
        ],
    )?;
    if let Some(inputs) = class.get("retry") {
        query(
            py,
            store,
            r#"
                INSERT INTO keeper_deployment_audit (key, event_seq, kind, detail)
                SELECT key, close_seq, 'unresolved', ?::jsonb FROM keeper_deployment
                WHERE key=? ORDER BY close_seq DESC LIMIT 1"#,
            &[&py.text(&inputs.to_string())?, &key],
        )?;
    }
    Ok(())
}
