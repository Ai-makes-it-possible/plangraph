//! Retain verified branch enrichment separately from immutable membership receipts.
use super::*;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS throughput_landing_branch(
    repo TEXT NOT NULL COLLATE NOCASE, landed_sha TEXT NOT NULL,
    pr INTEGER NOT NULL, head TEXT NOT NULL, branch TEXT NOT NULL,
    PRIMARY KEY(repo,landed_sha,pr,head)
);";

pub(in crate::throughput) type Branches = BTreeMap<String, BTreeMap<(u64, String), String>>;

/// Remove optional enrichment before comparing or digesting the immutable receipt.
pub(super) fn omit(envelope: &mut Value) {
    for part in envelope["parts"].as_array_mut().into_iter().flatten() {
        if let Some(fields) = part["source_receipt"].as_object_mut() {
            fields.remove("head_branch");
        }
    }
}

/// Add verified branch evidence only after the envelope has been admitted.
pub(super) fn enrich(
    db: &Connection,
    repo: &str,
    landed: &str,
    envelope: &Value,
) -> rusqlite::Result<()> {
    let mut insert = db.prepare(
        "INSERT INTO throughput_landing_branch VALUES(?1,?2,?3,?4,?5)
         ON CONFLICT DO UPDATE SET branch=''
         WHERE throughput_landing_branch.branch != excluded.branch",
    )?;
    for part in envelope["parts"].as_array().into_iter().flatten() {
        let Some(pr) = part["pr"].as_i64().filter(|pr| *pr > 0) else {
            continue;
        };
        let Some(head) = part["head"]
            .as_str()
            .filter(|head| pg_worker_core::lane_delete::valid_sha(head))
        else {
            continue;
        };
        let Some(branch) = part["source_receipt"]["head_branch"]
            .as_str()
            .filter(|branch| !branch.is_empty())
        else {
            continue;
        };
        insert.execute(params![repo, landed, pr, head, branch])?;
    }
    Ok(())
}

/// Read branch evidence by exact immutable membership key within the SQLite snapshot.
pub(in crate::throughput) fn branches(db: &Connection, repo: &str) -> rusqlite::Result<Branches> {
    let mut branches = Branches::new();
    if table_exists(db, "throughput_landing_branch")? {
        let mut statement = db.prepare(
            "SELECT landed_sha, pr, head, branch FROM throughput_landing_branch WHERE repo COLLATE NOCASE=?1"
        )?;
        let mut rows = statement.query([repo])?;
        while let Some(row) = rows.next()? {
            branches
                .entry(row.get(0)?)
                .or_default()
                .insert((row.get(1)?, row.get(2)?), row.get(3)?);
        }
    }
    Ok(branches)
}
/// Keep envelope identity and digest consistent with the new key; the backup retains the originals.
pub(in crate::throughput) fn move_envelopes(
    db: &Connection,
    old: &str,
    new: &str,
) -> Result<(), String> {
    let mut read = db
        .prepare("SELECT repo,landed_sha,envelope FROM throughput_landing_membership WHERE repo COLLATE NOCASE=?1")
        .map_err(database_error)?;
    let rows = read
        .query_map([old], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(database_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(database_error)?;
    let mut update = db.prepare(
        "UPDATE throughput_landing_membership SET envelope=?3,digest=?4 WHERE repo COLLATE NOCASE=?1 AND landed_sha=?2 AND envelope=?5",
    ).map_err(database_error)?;
    for (stored_repo, sha, before) in rows {
        let mut envelope: Value = serde_json::from_str(&before)
            .map_err(|_| "cannot migrate an invalid landing membership envelope")?;
        if !envelope["repo"]
            .as_str()
            .is_some_and(|name| same_repository(name, &stored_repo))
        {
            return Err("cannot migrate landing membership with an inconsistent repository".into());
        }
        envelope["repo"] = json!(new);
        let bytes = canonical(&envelope);
        let digest = format!("{:x}", Sha256::digest(bytes.as_bytes()));
        update
            .execute(rusqlite::params![stored_repo, sha, bytes, digest, before])
            .map_err(database_error)?;
    }
    Ok(())
}
