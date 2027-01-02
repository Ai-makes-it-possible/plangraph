//! Assemble, verify and publish one decision import in the Keeper transaction.
use super::super::decision_reads::head::{configured_origin, ProofMode};
use super::store::{self, document, execute, head, select};
use super::{all_projects, gate, invoke, refused, Object, Python, Raw, Result};
use crate::decision_ledger::{digest, log_text, DecisionLog, Import, Part};
use crate::land::{
    chain::{full_sha, lowercase_hex},
    finish_row,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

mod repair;

const VALID: &str = "invalid decision import metadata";

/// The same ordered response for a newly published import and for its replay.
#[derive(Deserialize, Serialize)]
struct Receipt {
    import_id: i64,
    blob_sha256: String,
    line_count: i64,
    next_id: i64,
}

/// Stage a part once, accepting only an exact replay of the stored request.
pub(super) fn stage<'py>(
    py: &'py Python,
    conn: &Object<'py>,
    input: Value,
) -> Result<Option<Object<'py>>> {
    let Ok(request) = serde_json::from_value::<Part>(input) else {
        return refused(py, "validation", VALID);
    };
    if !lowercase_hex(&request.blob_sha256, 64)
        || request.part == 0
        || request.part > request.parts
        || request.parts > i32::MAX as u32
    {
        return refused(py, "validation", VALID);
    }
    if let Err(reason) = log_text(request.content.as_bytes()) {
        return refused(py, "validation", &reason);
    }
    if request.part < request.parts && !request.content.ends_with('\n') {
        return refused(
            py,
            "validation",
            "a nonfinal decision import part must end at a line boundary",
        );
    }
    let blob = py.text(&request.blob_sha256)?;
    let part = py.int(request.part.into())?;
    let existing: Option<(u32, String)> = select(py, conn, "SELECT COALESCE(
        (SELECT json_build_array(parts,content)::text FROM decision_import_parts WHERE blob_sha256=? AND part=?),'null')",
        &[&blob, &part])?;
    if let Some((count, content)) = existing {
        if count != request.parts || content != request.content {
            return refused(
                py,
                "conflict",
                "decision import part is already stored with other content or count",
            );
        }
    } else {
        execute(
            py,
            conn,
            "INSERT INTO decision_import_parts (blob_sha256,part,parts,content) VALUES (?,?,?,?)",
            &[
                &blob,
                &part,
                &py.int(request.parts.into())?,
                &py.text(&request.content)?,
            ],
        )?;
    }
    py.json(&json!({"part":request.part})).map(Some)
}

/// A validated request pinned to the receipt observed before querying Git.
struct Prepared {
    request: Import,
    log: String,
    observed: Option<i64>,
}

/// Stage a part, or verify and publish a closing request across the request lock boundary.
pub(super) unsafe extern "C" fn receive(config: Raw, args: Raw) -> Raw {
    invoke(config, args, |py, config, args| {
        let (keeper, principal) = (args.tuple_at(0)?, args.tuple_at(1)?);
        let input: Value = args.tuple_at(2)?.decode_json()?;
        let router = py.decode(&principal.attr("role")?)? == "router";
        let projects: Vec<String> = principal.attr("projects")?.decode_json()?;
        let actor = py.decode(&principal.attr("name")?)?;
        let check = |conn: &Object<'_>| -> Result<bool> {
            if !gate(py, &keeper, &principal, false)? {
                return Ok(false);
            }
            if !store::installed(py, conn)? {
                refused(py, "unavailable", "decision ledger migration required")?;
                return Ok(false);
            }
            if !router && !all_projects(py, &config, conn, &projects)? {
                refused(
                    py,
                    "forbidden",
                    "decision import requires access to every project",
                )?;
                return Ok(false);
            }
            Ok(true)
        };
        let mut prepared = None;
        let reply = store::transaction(py, &keeper, &principal, "decision_import", |conn| {
            if !check(conn)? {
                return Ok(None);
            }
            if input.get("part").is_some() {
                return stage(py, conn, input);
            }
            prepared = prepare(py, conn, input)?;
            if prepared.is_some() {
                py.module("builtins")?.attr("None").map(Some)
            } else {
                Ok(None)
            }
        })?;
        if reply.is_none() {
            return Ok(None);
        }
        let Some(prepared) = prepared else {
            return Ok(reply);
        };
        let outside = py
            .module("plangraph.keeper.timing")?
            .method("outside_request_lock", &[])?;
        let proof = py.with(&outside, |_| {
            configured_origin(py, &config, ProofMode::Import)
        })?;
        store::transaction(py, &keeper, &principal, "decision_import", |conn| {
            if !check(conn)? {
                return Ok(None);
            }
            let proof = match proof {
                Ok(proof) => proof,
                Err(reason) => {
                    return refused(
                        py,
                        "forbidden",
                        &format!("protected decision proof unavailable ({reason})"),
                    )
                }
            };
            if proof.head != prepared.request.commit_sha || proof.log != prepared.log {
                return refused(
                    py,
                    "forbidden",
                    "import is not the protected decision log of the freshly fetched tip",
                );
            }
            let old = head(py, conn)?;
            if old.import_id != prepared.observed {
                return refused(py, "conflict", "decision import changed while reading protected main; retry from a fresh fetch");
            }
            let Prepared { request, log, .. } = prepared;
            publish(
                py,
                conn,
                &old,
                request,
                &log,
                (&actor, router, proof.reservation_floor),
            )
        })
    })
}

/// Reject malformed or incomplete requests before fetching protected main.
fn prepare(py: &Python, conn: &Object<'_>, input: Value) -> Result<Option<Prepared>> {
    let refusal = |reason: &str| -> Result<Option<Prepared>> {
        refused(py, "validation", reason)?;
        Ok(None)
    };
    let Ok(request) = serde_json::from_value::<Import>(input) else {
        return refusal(VALID);
    };
    if !lowercase_hex(&request.blob_sha256, 64)
        || !full_sha(&request.commit_sha)
        || request.parts == 0
        || request.parts > i32::MAX as u32
        || !(1..i64::MAX).contains(&request.next_id)
    {
        return refusal(VALID);
    }
    let parts: Option<String> = select(
        py,
        conn,
        "SELECT COALESCE(to_json(
        CASE WHEN count(*)=? AND bool_and(parts=?) THEN string_agg(content,'' ORDER BY part) END
        )::text,'null') FROM decision_import_parts WHERE blob_sha256=?",
        &[
            &py.int(request.parts.into())?,
            &py.int(request.parts.into())?,
            &py.text(&request.blob_sha256)?,
        ],
    )?;
    let Some(log) = parts else {
        return refusal("decision import is missing a part or its part counts disagree");
    };
    if digest(log.as_bytes()) != request.blob_sha256 {
        return refusal("decision import SHA-256 differs from the joined parts");
    }
    if let Err(reason) = log_text(log.as_bytes()).and_then(DecisionLog::parse) {
        return refusal(&reason);
    }
    Ok(Some(Prepared {
        request,
        log,
        observed: head(py, conn)?.import_id,
    }))
}

/// Store a full base or carry forward into the existing one under the write lock.
fn publish<'py>(
    py: &'py Python,
    conn: &Object<'py>,
    old: &store::Head,
    request: Import,
    log: &str,
    (actor, router, reserved): (&str, bool, u64),
) -> Result<Option<Object<'py>>> {
    let prior = old
        .import_id
        .map(|id| store::import_receipt(py, conn, id))
        .transpose()?;
    let Ok(floor) = i64::try_from(finish_row::next_decision(&[log])) else {
        return refused(
            py,
            "validation",
            "decision id is outside the supported range",
        );
    };
    let Ok(reserved) = i64::try_from(reserved) else {
        return refused(
            py,
            "validation",
            "protected decision reservation exceeds the numeric range",
        );
    };
    let floor = reserved
        .max(floor)
        .max(prior.as_ref().map_or(1, |prior| prior.next_id));
    if !router && request.next_id > floor {
        return refused(
            py,
            "forbidden",
            "only router may reserve IDs above the protected log and remote reservations",
        );
    }
    let next = request.next_id.max(floor);
    let line_count = log.lines().count() as i64;
    if let Some((id, prior)) = old.import_id.zip(prior.as_ref()) {
        if prior.commit_sha == request.commit_sha
            && prior.blob_sha256 == request.blob_sha256
            && prior.highest_seq == old.seq
            && prior.next_id == next
            && document(py, conn, old)? == log
        {
            return py
                .json(&Receipt {
                    import_id: id,
                    blob_sha256: request.blob_sha256,
                    line_count,
                    next_id: next,
                })
                .map(Some);
        }
    }

    let (base_id, highest_seq, new_base) = if old.seq == 0 {
        (None, 0, None)
    } else {
        let base = prior
            .ok_or("cannot carry decision rows without a full base")?
            .base_id;
        let before = document(py, conn, old)?;
        let carried = match store::carried_rows(&before, log) {
            Ok(rows) => rows,
            Err(reason) => return refused(py, "conflict", &reason),
        };
        let base_text = document(
            py,
            conn,
            &store::Head {
                import_id: Some(base),
                seq: 0,
            },
        )?;
        let repair_prefix = pg_worker_core::review_split::decision_repair_prefix(&base_text);
        let (base_id, new_base) = if let Some(repair_prefix) = repair_prefix {
            if !router {
                return refused(
                    py,
                    "forbidden",
                    "only router may repair a malformed decision base with saved rows",
                );
            }
            let saved = store::since(py, conn, 0, old.seq)?;
            let expected_rows = carried
                .iter()
                .rev()
                .map(|row| row.line)
                .chain(saved.iter().rev().map(|row| row.line.as_str()));
            match repair::base(&base_text, repair_prefix, log, expected_rows) {
                Ok(repaired) => (None, Some(repaired)),
                Err(reason) => return refused(py, "conflict", &reason),
            }
        } else {
            (Some(base), None)
        };
        let mut seq = old.seq;
        for row in carried {
            seq = store::insert(py, conn, row, actor)?;
        }
        (base_id, seq, new_base)
    };
    let id: i64 = select(
        py,
        conn,
        "INSERT INTO decision_imports
        (commit_sha,blob_sha256,line_count,next_id,imported_by,base_import_id,highest_seq)
        VALUES (?,?,?,?,?,?,?) RETURNING to_json(id)::text",
        &[
            &py.text(&request.commit_sha)?,
            &py.text(&request.blob_sha256)?,
            &py.int(line_count)?,
            &py.int(next)?,
            &py.text(actor)?,
            &py.json(&base_id)?,
            &py.int(highest_seq)?,
        ],
    )?;
    if base_id.is_none() {
        let base: Vec<_> = new_base
            .as_deref()
            .unwrap_or(log)
            .split_inclusive('\n')
            .collect();
        let encoded = serde_json::to_string(&base).map_err(|error| error.to_string())?;
        execute(
            py,
            conn,
            "INSERT INTO decision_import_lines (import_id,line_no,line)
            SELECT ?,ordinality,value FROM jsonb_array_elements_text(?::jsonb) WITH ORDINALITY",
            &[&py.int(id)?, &py.text(&encoded)?],
        )?;
    }
    if document(
        py,
        conn,
        &store::Head {
            import_id: Some(id),
            seq: highest_seq,
        },
    )? != log
    {
        return refused(py, "conflict", "decision document rebuilt from the full base and saved rows differs from the protected log bytes");
    }
    py.json(&Receipt {
        import_id: id,
        blob_sha256: request.blob_sha256,
        line_count,
        next_id: next,
    })
    .map(Some)
}
