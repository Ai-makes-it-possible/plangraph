//! Assemble, verify and publish one decision import in the Keeper transaction.
use super::super::decision_reads::head::UNDER_LOCK_SECONDS;
use super::store::{self, document, execute, head, select, since};
use super::{refused, Object, Python, Result};
use crate::decision_ledger::{digest, log_text, Import, Part};
use crate::land::{
    chain::{full_sha, lowercase_hex},
    finish_row, git,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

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

/// Validate the pinned protected blob and get the highest remote reservation.
fn protected_floor(
    py: &Python,
    config: &Object<'_>,
    commit: &str,
    want: &str,
) -> Result<Option<u64>> {
    let file = config.attr("decisions_file")?;
    if !file.truth()? {
        return Ok(None);
    }
    let path = config.method("_resolve", &[&file])?;
    let path = py.decode(&py.module("builtins")?.method("str", &[&path])?)?;
    let file = Path::new(&path);
    if !file.ends_with(finish_row::DECISIONS_LOG) {
        return Ok(None);
    };
    let repo = file.ancestors().nth(3).ok_or("invalid decisions_file")?;
    py.native(|| {
        let main = "refs/remotes/origin/main";
        let verified = git::out(repo, &["merge-base", commit, main]).is_ok_and(|sha| sha == commit)
            && git::bytes(
                repo,
                &[
                    "cat-file",
                    "blob",
                    &format!("{commit}:{}", finish_row::DECISIONS_LOG),
                ],
            )
            .is_ok_and(|bytes| digest(&bytes) == want);
        verified
            .then(|| {
                crate::decision_ledger::transfer::remote_floor(
                    repo,
                    Duration::from_secs(UNDER_LOCK_SECONDS as u64),
                )
            })
            .transpose()
    })
}

/// Publish exactly the bytes the sender supplied, or roll back the entire import.
pub(super) fn close<'py>(
    py: &'py Python,
    conn: &Object<'py>,
    config: &Object<'py>,
    input: Value,
    actor: &str,
    router: bool,
) -> Result<Option<Object<'py>>> {
    let Ok(request) = serde_json::from_value::<Import>(input) else {
        return refused(py, "validation", VALID);
    };
    if !lowercase_hex(&request.blob_sha256, 64)
        || !full_sha(&request.commit_sha)
        || request.parts == 0
        || request.parts > i32::MAX as u32
        || !(1..i64::MAX).contains(&request.next_id)
    {
        return refused(py, "validation", VALID);
    }
    let blob = py.text(&request.blob_sha256)?;
    let existing: Option<Receipt> = select(
        py,
        conn,
        "SELECT COALESCE(
        (SELECT json_build_object('import_id',id,'line_count',line_count,'next_id',next_id,
            'blob_sha256',blob_sha256)::text FROM decision_imports WHERE blob_sha256=?),'null')",
        &[&blob],
    )?;
    if let Some(existing) = existing {
        if request.next_id > existing.next_id {
            return refused(
                py,
                "conflict",
                "decision import replay requests a higher ID floor than the original receipt",
            );
        }
        return py.json(&existing).map(Some);
    }
    let protected = if router {
        None
    } else {
        let Some(reserved) =
            protected_floor(py, config, &request.commit_sha, &request.blob_sha256)?
        else {
            return refused(
                py,
                "forbidden",
                "import is not the protected decision log of the named commit",
            );
        };
        Some(reserved)
    };
    let parts: Option<String> = select(
        py,
        conn,
        "SELECT COALESCE(to_json(
        CASE WHEN count(*)=? AND bool_and(parts=?) THEN string_agg(content,'' ORDER BY part) END
        )::text,'null') FROM decision_import_parts WHERE blob_sha256=?",
        &[
            &py.int(request.parts.into())?,
            &py.int(request.parts.into())?,
            &blob,
        ],
    )?;
    let Some(log) = parts else {
        return refused(
            py,
            "validation",
            "decision import is missing a part or its part counts disagree",
        );
    };
    if digest(log.as_bytes()) != request.blob_sha256 {
        return refused(
            py,
            "validation",
            "decision import SHA-256 differs from the joined parts",
        );
    }
    if let Err(reason) = log_text(log.as_bytes()) {
        return refused(py, "validation", &reason);
    }
    let old = head(py, conn)?;
    let previous = document(py, conn, &old)?;
    let rows = since(py, conn, 0, old.seq)?;
    let (base, carried) = match store::carry_plan(&previous, &log, &rows) {
        Ok(plan) => plan,
        Err(reason) => return refused(py, "conflict", &reason),
    };
    let Ok(floor) = i64::try_from(finish_row::next_decision(&[&log])) else {
        return refused(
            py,
            "validation",
            "decision id is outside the supported range",
        );
    };
    let prior: i64 = select(
        py,
        conn,
        "SELECT COALESCE(MAX(next_id),1)::text FROM decision_imports",
        &[],
    )?;
    let Ok(reserved) = i64::try_from(protected.unwrap_or(1)) else {
        return refused(
            py,
            "validation",
            "protected decision reservation exceeds the numeric range",
        );
    };
    if !router && request.next_id > reserved.max(floor).max(prior) {
        return refused(
            py,
            "forbidden",
            "only router may reserve IDs above the protected log and remote reservations",
        );
    }
    let next = request.next_id.max(reserved).max(floor).max(prior);
    let line_count = log.lines().count() as i64;
    let id: i64 = select(py, conn, "INSERT INTO decision_imports
        (commit_sha,blob_sha256,line_count,next_id,imported_by) VALUES (?,?,?,?,?) RETURNING to_json(id)::text",
        &[&py.text(&request.commit_sha)?, &blob, &py.int(line_count)?, &py.int(next)?, &py.text(actor)?])?;
    let encoded = serde_json::to_string(&base).map_err(|e| e.to_string())?;
    execute(
        py,
        conn,
        "INSERT INTO decision_import_lines (import_id,line_no,line)
        SELECT ?,ordinality,value FROM jsonb_array_elements_text(?::jsonb) WITH ORDINALITY",
        &[&py.int(id)?, &py.text(&encoded)?],
    )?;
    for row in carried {
        store::insert(py, conn, row, actor)?;
    }
    if document(py, conn, &head(py, conn)?)? != log {
        return refused(
            py,
            "conflict",
            "decision document rebuilt from the table differs from the received bytes",
        );
    }
    py.json(&Receipt {
        import_id: id,
        blob_sha256: request.blob_sha256,
        line_count,
        next_id: next,
    })
    .map(Some)
}
