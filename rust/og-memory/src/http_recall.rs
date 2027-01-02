//! Approved companion mapping; never falls back to legacy projections.
use super::{Http, Request};
use crate::{
    io::{Error, Held, Receipt, Saved, Snapshot, Transport, Unfinished},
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
const STATES: &str = "query memoryRecallStates($project: String) {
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
    fn finish(&mut self, fact: &Validated, expected: &str) -> Result<Receipt, Error> {
        self.preflight_write(fact.envelope())?;
        self.finish_record(fact, expected)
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
            let unfinished = snapshot.unfinished.iter().map(|u| &u.envelope);
            for envelope in snapshot.facts.iter().map(|f| &f.envelope).chain(unfinished) {
                policy.guard(envelope)?;
            }
        }
        Ok(snapshot)
    }
    /// The complete rows of an answer for exactly the pinned commit.
    fn pinned_rows<'a>(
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
    let (mut facts, mut unfinished, mut secret_rows) = (Vec::new(), Vec::new(), Vec::new());
    for row in records {
        let identity = key(row)?;
        if identity.0 != project {
            return Err("other project".into());
        }
        if !seen.insert(identity) {
            return Err("duplicate record".into());
        }
        let state = by_identity.remove(&identity);
        let stateless = state.is_none();
        let envelope = envelope(row, identity, stateless, caps);
        // A key that no record may carry leaves the reader empty.
        let key = if shows(identity, caps) {
            identity
        } else {
            (project, "", "")
        };
        match (envelope, state.map(saved_state)) {
            // Sound in structure and key, but its text reads as a secret.
            (Err(why), Some(Ok(_)))
                if why == SECRET
                    && matches!(
                        key_refusal(identity, caps),
                        None | Some(crate::Refusal::Secret)
                    ) =>
            {
                secret_rows.push(row_fields(row, identity));
            }
            (envelope, Some(Ok((receipt, superseded)))) => facts.push(Saved {
                envelope: envelope?,
                receipt,
                superseded,
            }),
            // No finished state: only this key is closed. A row that cannot be
            // read keeps at most its key and is never finished.
            (envelope, _) => unfinished.push(Unfinished {
                finishable: stateless && envelope.is_ok(),
                envelope: envelope.unwrap_or_else(|_| key_only(key)),
            }),
        }
    }
    if !by_identity.is_empty() {
        return Err("state without record".into());
    }
    let (facts, unfinished, held) = split(facts, unfinished, &secret_rows);
    Ok(Snapshot {
        graph_commit: commit.into(),
        facts,
        unfinished,
        held,
    })
}

const SECRET: &str = "record Secret";

/// The text fields of a stored row: kind, slug, content, source, actor, relations.
fn row_fields(row: &Value, identity: (&str, &str, &str)) -> Vec<String> {
    let mut fields = vec![identity.1.to_string(), identity.2.to_string()];
    for name in [
        "content",
        "sourceType",
        "sourcePath",
        "sourceHash",
        "actor",
        "relationsJson",
    ] {
        fields.push(row[name].as_str().unwrap_or_default().to_string());
    }
    fields
}

/// The values the secret check found in one text: a token whose removal makes
/// the text pass. Names of settings and plain words are not values.
fn found_values(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text.to_string();
    while crate::secret::contains(&rest) {
        let value = rest
            .split(|c: char| {
                !(c.is_ascii_alphanumeric() || matches!(c, '+' | '_' | '-' | '/' | '.'))
            })
            .filter(|t| t.bytes().any(|b| b.is_ascii_digit()) || t.len() >= 16)
            .find(|t| !crate::secret::contains(&rest.replace(t, " ")))
            .map(str::to_string);
        let Some(value) = value else { break };
        rest = rest.replace(&value, " ");
        found.push(value);
    }
    found
}

/// Split the rows into those kept and those held. The held ones are the rows
/// read as secrets (`rows`) and every kept row that carries one of the values
/// found in them, literally in any text field. No row is ever changed.
fn split(
    facts: Vec<Saved>,
    unfinished: Vec<Unfinished>,
    rows: &[Vec<String>],
) -> (Vec<Saved>, Vec<Unfinished>, Vec<Held>) {
    let found: Vec<String> = rows
        .iter()
        .flatten()
        .flat_map(|t| found_values(t))
        .collect();
    let mut held: Vec<Held> = rows
        .iter()
        .map(|f| Held::new(&f[0], &f[1], &found))
        .collect();
    let carries = |e: &Envelope| {
        let relations = e.relations.iter().flat_map(|r| [&r.edge, &r.target_slug]);
        [
            &e.kind,
            &e.slug,
            &e.content,
            &e.source.r#type,
            &e.source.path,
        ]
        .into_iter()
        .chain([&e.source.hash, &e.actor])
        .chain(relations)
        .any(|t| found.iter().any(|v| t.contains(v.as_str())))
    };
    let (out, kept): (Vec<_>, Vec<_>) = facts.into_iter().partition(|f| carries(&f.envelope));
    let (gone, open): (Vec<_>, Vec<_>) = unfinished.into_iter().partition(|u| carries(&u.envelope));
    let named = out
        .iter()
        .map(|f| &f.envelope)
        .chain(gone.iter().map(|u| &u.envelope));
    held.extend(named.map(|e| Held::new(&e.kind, &e.slug, &found)));
    (kept, open, held)
}

/// The stored record of one key, verified. A row without its state may also
/// have no actor.
fn envelope(
    row: &Value,
    identity: (&str, &str, &str),
    stateless: bool,
    caps: &crate::Capabilities,
) -> Result<Envelope, String> {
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
        actor: if stateless && row["actor"].is_null() {
            String::new()
        } else {
            text(row, "actor")?.into()
        },
        relations: serde_json::from_str(relations_text).map_err(|_| "invalid relations")?,
    };
    // Structure first: a row that reads as a secret is held only when it is sound.
    if serde_json::to_string(&envelope.relations).map_err(|_| "invalid relations")?
        != relations_text
    {
        return Err("invalid relations".into());
    }
    crate::validate(&envelope, caps).map_err(|refusal| format!("record {refusal:?}"))?;
    Ok(envelope)
}

fn saved_state(state: &Value) -> Result<(Receipt, bool), String> {
    let receipt = text(state, "receiptJson")?;
    let parsed: Value = serde_json::from_str(receipt).map_err(|_| "invalid receipt")?;
    if text(&parsed, "graph_commit_id")?.is_empty()
        || !parsed["created_at"].is_number()
        || !parsed["graph_manifest_version"].is_number()
    {
        return Err("invalid receipt".into());
    }
    let superseded = state["superseded"].as_bool().ok_or("missing superseded")?;
    Ok((Receipt(receipt.into()), superseded))
}

/// Whether kind and slug pass what a normal record with them would have to pass.
fn shows(identity: (&str, &str, &str), caps: &crate::Capabilities) -> bool {
    key_refusal(identity, caps).is_none()
}

/// Why a key alone is refused, if it is.
fn key_refusal(identity: (&str, &str, &str), caps: &crate::Capabilities) -> Option<crate::Refusal> {
    let mut probe = key_only(identity);
    probe.version = 1;
    probe.source.hash = "probe".into();
    crate::validate(&probe, caps).err()
}

fn key_only((project, kind, slug): (&str, &str, &str)) -> Envelope {
    Envelope {
        version: 0,
        project: project.into(),
        kind: kind.into(),
        slug: slug.into(),
        content: String::new(),
        source: Source {
            r#type: String::new(),
            path: String::new(),
            hash: String::new(),
        },
        actor: String::new(),
        relations: vec![],
    }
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
