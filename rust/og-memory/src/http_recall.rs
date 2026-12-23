//! Approved companion mapping; never falls back to legacy projections.
use super::{Http, Request};
use crate::{
    io::{Error, Receipt, Saved, Snapshot, Transport},
    Envelope, Source, Validated,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

#[path = "approved_schema.rs"]
mod approved_schema;
const SCHEMA: &str = approved_schema::SCHEMA;
pub(super) fn capabilities() -> crate::Capabilities {
    crate::Capabilities::from_schema(SCHEMA)
}
static CAPS: OnceLock<crate::Capabilities> = OnceLock::new();
// Live 0.13 grammar (checked against the server): a query declares `()` even
// without parameters, filters by property match inside `match` (there is no
// `where` clause), and names a row key `var.prop` unless the column is aliased.
const RESOLVE: &str =
    "query memorySnapshot() { match { $n: Project } return { $n.slug as slug } limit 1 }";

pub(super) const RECORDS: &str = "query memoryRecallRecords($project: String) {
  match { $n: MemoryRecord { project: $project } }
  return { $n.project as project, $n.kind as kind, $n.slug as slug,
           $n.content as content, $n.version as version, $n.sourceType as sourceType,
           $n.sourcePath as sourcePath, $n.sourceHash as sourceHash, $n.actor as actor,
           $n.relationsJson as relationsJson }
}";
pub(super) const STATES: &str = "query memoryRecallStates($project: String) {
  match { $n: MemorySavedState { project: $project } }
  return { $n.project as project, $n.kind as kind, $n.slug as slug,
           $n.receiptJson as receiptJson, $n.superseded as superseded }
}";

fn text<'a>(row: &'a Value, field: &str) -> Result<&'a str, String> {
    row.get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing {field}"))
}
fn key(row: &Value) -> Result<(&str, &str, &str), String> {
    Ok((
        text(row, "project")?,
        text(row, "kind")?,
        text(row, "slug")?,
    ))
}
pub(super) fn rows(response: &Value) -> Result<(&str, &[Value]), Error> {
    let commit = text(response, "graph_commit_id").map_err(|_| Error::Unverified)?;
    let rows = response["rows"].as_array().ok_or(Error::Unverified)?;
    if commit.is_empty()
        || response["row_count"].as_u64() != Some(rows.len() as u64)
        || response
            .get("next_page_token")
            .is_some_and(|v| !v.is_null())
    {
        return Err(Error::Unverified);
    }
    Ok((commit, rows))
}

impl Transport for Http {
    fn preflight_write(&self, fact: &Envelope) -> Result<(), Error> {
        self.writer
            .as_ref()
            .map_or(Ok(()), |policy| policy.guard(fact))
    }
    /// Keep the central baseline outside writer and alternate graph read paths.
    fn supports_local_copy(&self) -> bool {
        self.is_plangraph()
    }
    fn take_failure(&mut self) -> Option<String> {
        self.failure.take()
    }
    fn read(&mut self, project: &str) -> Result<Snapshot, Error> {
        self.read_snapshot(project, None)
    }
    fn commit(&mut self, fact: &Validated, expected: &str) -> Result<Receipt, Error> {
        self.preflight_write(fact.envelope())?;
        self.publish(fact, expected)
    }
    fn mark_superseded(&mut self, fact: &Saved, expected: &str) -> Result<(), Error> {
        if let Some(policy) = &self.writer {
            policy.guard(&fact.envelope)?;
        }
        self.supersede(fact, expected)
    }
}
impl Http {
    pub(super) fn read_at(&self, project: &str, commit: &str) -> Result<Snapshot, Error> {
        self.read_snapshot(project, Some(commit))
    }
    /// Reconstruct one scope from records and states pinned to a single commit.
    fn read_snapshot(&self, project: &str, pinned: Option<&str>) -> Result<Snapshot, Error> {
        if !crate::slug_ok(project) || project.starts_with("routing-") {
            return Err(Error::InvalidScope);
        }
        if self.writer.is_some() && !matches!(project, "global" | "plangraph") {
            return Err(Error::InvalidScope);
        }
        let resolved;
        let commit = if let Some(commit) = pinned {
            commit
        } else {
            resolved = self.post(
                "read-head",
                "query",
                &Request {
                    query: RESOLVE,
                    params: json!({}),
                },
                None,
            )?;
            text(&resolved, "graph_commit_id").unwrap_or_default()
        };
        if commit.is_empty() {
            self.note("read-head", "incomplete-answer");
            return Err(Error::Unverified);
        }
        // snapshot is a top-level HTTP request field, never a GQ parameter.
        let records = self.post_snapshot("read-records", RECORDS, project, commit)?;
        let records = self.pinned_rows("read-records", &records, commit)?;
        let states = self.post_snapshot("read-states", STATES, project, commit)?;
        let states = self.pinned_rows("read-states", &states, commit)?;
        let snapshot = decode(project, commit, records, states).map_err(|why| {
            self.note("decode", why);
            Error::Unverified
        })?;
        if let Some(policy) = &self.writer {
            for fact in &snapshot.facts {
                policy.guard(&fact.envelope)?;
            }
        }
        Ok(snapshot)
    }
    /// The complete rows of an answer for exactly the pinned commit.
    pub(super) fn pinned_rows<'a>(
        &self,
        step: &str,
        response: &'a Value,
        commit: &str,
    ) -> Result<&'a [Value], Error> {
        let (read, rows) = rows(response).inspect_err(|_| self.note(step, "incomplete-answer"))?;
        if read != commit {
            self.note(step, "other-commit");
            return Err(Error::Unverified);
        }
        Ok(rows)
    }
}

/// The receipt text and superseded flag of one state row.
pub(super) fn stored_state(state: &Value) -> Result<(String, bool), String> {
    let receipt = text(state, "receiptJson")?;
    let parsed: Value = serde_json::from_str(receipt).map_err(|_| "invalid receipt")?;
    if text(&parsed, "graph_commit_id")?.is_empty()
        || !parsed["created_at"].is_number()
        || !parsed["graph_manifest_version"].is_number()
    {
        return Err("invalid receipt".into());
    }
    let superseded = state["superseded"].as_bool().ok_or("missing superseded")?;
    Ok((receipt.into(), superseded))
}

/// The V1 columns that a graph may hold rows without.
fn lacks_later_columns(row: &Value) -> bool {
    let texts = [
        "sourceType",
        "sourcePath",
        "sourceHash",
        "actor",
        "relationsJson",
    ];
    !row["version"].is_u64() || texts.iter().any(|field| !row[*field].is_string())
}

/// Such a row without a state is unfinished under version 0, which no write
/// accepts: it stays in sight and is never replaced.
fn old_row(row: &Value, identity: (&str, &str, &str)) -> Result<Saved, String> {
    let or_empty = |field: &str| row[field].as_str().unwrap_or_default().to_owned();
    Ok(Saved {
        envelope: Envelope {
            version: 0,
            project: identity.0.into(),
            kind: identity.1.into(),
            slug: identity.2.into(),
            content: text(row, "content")?.into(),
            source: Source {
                r#type: or_empty("sourceType"),
                path: or_empty("sourcePath"),
                hash: or_empty("sourceHash"),
            },
            actor: or_empty("actor"),
            relations: vec![],
        },
        receipt: Receipt(String::new()),
        superseded: false,
    })
}

/// `receipt` naming the version of `e` and the hash of everything a reader sees
/// of it; its key already holds the project and the slug.
pub(super) fn bind_to(receipt: &str, e: &Envelope) -> String {
    let mut value: Value = serde_json::from_str(receipt).unwrap_or_default();
    let source = [&e.source.r#type, &e.source.path, &e.source.hash];
    let relations: Vec<_> = e
        .relations
        .iter()
        .map(|r| [&r.edge, &r.target_slug])
        .collect();
    let seen = json!([e.kind, e.content, e.actor, source, relations]).to_string();
    value["fact_version"] = json!(e.version);
    value["content_hash"] = json!(crate::memory_file::content_hash(seen.as_bytes()));
    value.to_string()
}

/// What a stored state says of this record. Only a receipt made for exactly this
/// record confirms it. One of a released version names no content: it confirms
/// nothing and its flag stands. One made for another record says nothing.
fn confirmed((receipt, superseded): (String, bool), e: &Envelope) -> (String, bool) {
    let stored = serde_json::from_str::<Value>(&receipt).unwrap_or_default();
    if serde_json::from_str::<Value>(&bind_to(&receipt, e)).is_ok_and(|v| v == stored) {
        (receipt, superseded)
    } else {
        (
            String::new(),
            superseded && stored["content_hash"].is_null(),
        )
    }
}

/// Reconstruct verified envelopes shared by the HTTP reader and the local copy.
/// The error names what is wrong with the stored rows, never their values.
pub(crate) fn decode(
    project: &str,
    commit: &str,
    records: &[Value],
    states: &[Value],
) -> Result<Snapshot, String> {
    let caps = CAPS.get_or_init(|| crate::Capabilities::from_schema(SCHEMA));
    let mut by_identity = BTreeMap::new();
    for state in states {
        if by_identity.insert(key(state)?, state).is_some() {
            return Err("duplicate state".into());
        }
    }
    let mut seen = BTreeSet::new();
    let mut facts = Vec::new();
    for row in records {
        let identity = key(row)?;
        if identity.0 != project {
            return Err("other project".into());
        }
        if !seen.insert(identity) {
            return Err("duplicate record".into());
        }
        let state = by_identity.remove(&identity);
        if state.is_none() && lacks_later_columns(row) {
            facts.push(old_row(row, identity)?);
            continue;
        }
        let relations_text = text(row, "relationsJson")?;
        let envelope = Envelope {
            version: row["version"]
                .as_u64()
                .and_then(|v| v.try_into().ok())
                .ok_or("missing version")?,
            project: identity.0.into(),
            kind: identity.1.into(),
            slug: identity.2.into(),
            content: text(row, "content")?.into(),
            source: Source {
                r#type: text(row, "sourceType")?.into(),
                path: text(row, "sourcePath")?.into(),
                hash: text(row, "sourceHash")?.into(),
            },
            actor: text(row, "actor")?.into(),
            relations: serde_json::from_str(relations_text).map_err(|_| "invalid relations")?,
        };
        crate::validate(&envelope, caps).map_err(|refusal| format!("record {refusal:?}"))?;
        if serde_json::to_string(&envelope.relations).map_err(|_| "invalid relations")?
            != relations_text
        {
            return Err("invalid relations".into());
        }
        // A record without a confirming state is an unfinished write: it is returned
        // without a receipt, so it is not saved and writers still see it.
        let stored = state.map(stored_state).transpose()?;
        let (receipt, superseded) = stored.map(|s| confirmed(s, &envelope)).unwrap_or_default();
        facts.push(Saved {
            envelope,
            receipt: Receipt(receipt),
            superseded,
        });
    }
    if !by_identity.is_empty() {
        return Err("state without record".into());
    }
    Ok(Snapshot {
        graph_commit: commit.into(),
        facts,
    })
}

#[test]
fn read_queries_use_the_live_grammar_and_alias_every_column() {
    for query in [RESOLVE, RECORDS, STATES] {
        let (head, body) = query.split_once('{').unwrap();
        assert!(head.contains('('), "parameters must be declared: {head}");
        assert!(!body.contains("where"), "0.13 has no where clause: {query}");
        let columns = body.split("return {").nth(1).unwrap();
        let columns = columns.split('}').next().unwrap();
        for column in columns.split(',') {
            assert!(column.contains(" as "), "unaliased column {column}");
        }
    }
}
