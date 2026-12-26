//! Report committed Keeper outcomes and scheduled shadow observations.
use super::*;
use crate::ci_watch::keeper::{http, Http, SliceKeeper};
use serde_json::json;

pub(in crate::keeper_policy::refresh_preview) fn shadow_lines() -> Vec<Value> {
    REQUEST.with_borrow(|request| {
        request
            .shadow
            .iter()
            .map(|(key, reason)| json!({"key":key, "state":"would refuse", "reason":reason}))
            .collect()
    })
}

pub(in super::super) fn attach_shadow(
    py: &Python,
    reply: &Object<'_>,
    verb: &Object<'_>,
) -> Result<()> {
    if py.decode(verb)? == "close_merged_auto" {
        let lines = shadow_lines();
        if !lines.is_empty() {
            reply.method(
                "__setitem__",
                &[&py.text("close_proof_shadow")?, &py.json(&lines)?],
            )?;
        }
    }
    Ok(())
}

/// Publish only committed closes; a transaction that rolled back never gets a done record.
pub(in super::super) fn finish(py: &Python, handler: &Object<'_>) -> Result<()> {
    finish_with(py, handler, |publication| {
        py.native(|| report_incident(publication, incident_client))
    })
}

/// Re-read the committed row and report a watch failure before publishing its outcome.
pub(in super::super) fn finish_with(
    py: &Python,
    handler: &Object<'_>,
    report: impl Fn(&Publication) -> Result<()>,
) -> Result<()> {
    let request = REQUEST.take();
    if request.publications.is_empty() {
        return Ok(());
    }
    let server = handler.attr("server")?;
    let reader = server.method("read_store", &[])?;
    let publications = py.with(&reader, |view| {
        let mut ready = Vec::new();
        for (_, publication) in request.publications {
            let key = py.text(publication.key())?;
            let row: Value = view.method("_item", &[&key])?.decode_json()?;
            if publication.expects_done() == (row["state"] == "done") {
                ready.push(publication);
            }
        }
        Ok(ready)
    })?;
    for publication in publications {
        if publication.failed {
            if let Err(error) = report(&publication) {
                eprintln!(
                    "keeper: close proof incident: {}",
                    pg_worker_core::redact::redact(&error)
                );
            }
        }
        if let Err(error) = py.native(|| publish(publication)) {
            eprintln!(
                "keeper: close proof outcome: {}",
                pg_worker_core::redact::redact(&error)
            );
        }
    }
    Ok(())
}

pub(in super::super) fn incident_condition(
    py: &Python,
    args: &Object<'_>,
) -> Result<Option<String>> {
    let body: Value = args.tuple_at(2)?.decode_json()?;
    let Some(key) = body["key"]
        .as_str()
        .filter(|key| crate::merge_close::named::qualified(key))
    else {
        return Ok(None);
    };
    if body["if_open"] != true {
        return Ok(None);
    }
    let principal = args.tuple_at(3)?;
    let role = py.decode(&principal.attr("role")?)?;
    if !matches!(role.as_str(), "router" | "l1") {
        return Ok(None);
    }
    if role != "router" {
        let projects: Vec<String> = principal.attr("projects")?.decode_json()?;
        if !key
            .split_once(':')
            .is_some_and(|(project, _)| projects.iter().any(|name| name == project))
        {
            return Ok(None);
        }
    }
    let store = args.tuple_at(0)?.attr("server")?.attr("store")?;
    let row: Value = store.method("_item", &[&py.text(key)?])?.decode_json()?;
    Ok(
        (row.is_null() || matches!(row["state"].as_str(), Some("done" | "cancelled")))
            .then(|| "conditional incident requires an active item".into()),
    )
}

/// Resolve the account that is authorized to record close-proof incidents.
fn incident_client() -> Result<Http> {
    let mut env: BTreeMap<_, _> = std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    if let Some(token) = env.get("PG_CLOSE_PROOF_INCIDENT_TOKEN_FILE").cloned() {
        env.insert("PG_TOKEN_FILE".into(), token);
    }
    http(&env)
}

pub(in super::super) trait IncidentKeeper {
    fn show(&mut self, key: &str) -> Result<Option<Value>>;
    fn incident_if_open(&self, key: &str, note: &str) -> Result<()>;
}

impl IncidentKeeper for Http {
    fn show(&mut self, key: &str) -> Result<Option<Value>> {
        SliceKeeper::show(self, key)
    }

    fn incident_if_open(&self, key: &str, note: &str) -> Result<()> {
        Http::incident_if_open(self, key, note)
    }
}

/// Serialize the batch's watch report and check for a previously published incident.
pub(in super::super) fn report_incident<K: IncidentKeeper>(
    publication: &Publication,
    connect: impl FnOnce() -> Result<K>,
) -> Result<()> {
    let lock = publication.incident_lock()?;
    let _lock = pg_worker_core::lockfile::lock_private(&lock, std::time::Duration::ZERO)
        .map_err(|error| error.to_string())?;
    let mut keeper = connect()?;
    let note = publication.incident();
    let sent = publication.batch_keys().try_fold(false, |sent, key| {
        if sent {
            return Ok(true);
        }
        keeper
            .show(key)?
            .as_ref()
            .map(|item| incident_present(&item["incidents"], &note))
            .ok_or_else(|| "Keeper could not read an incident target".to_owned())
    })?;
    if !sent {
        keeper.incident_if_open(publication.key(), &note)?;
    }
    Ok(())
}

/// Recognize the exact batch-level note across all of its items.
fn incident_present(incidents: &Value, text: &str) -> bool {
    incidents
        .as_array()
        .is_some_and(|rows| rows.iter().any(|row| row["text"] == text))
}
