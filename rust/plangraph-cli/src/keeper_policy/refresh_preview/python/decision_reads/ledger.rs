//! Keeper-backed decision reads, including the closing proof.
use super::super::{
    batch::{invoke, method},
    decision_rows::{connection, names, source, store},
    delivery::refused,
    MethodDef, Object, Python, Raw, Result,
};
use super::{scoped, HANDLER};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, sync::Mutex};

const CONFIG: &str = "_native_decision_ledger_config";
static FETCH: MethodDef = method(c"native_decision_fetch_row", fetch);
static PREMISE: MethodDef = method(c"native_decision_premise", premise);

/// Bind an adapter's source once to the runtime configuration.
pub(super) fn install(py: &Python, config: &Object<'_>) -> Result<()> {
    if source(py, config)? != "keeper" {
        return Ok(());
    }
    let adapter = py
        .module("plangraph.keeper.evidence_decisions")?
        .attr("DecisionsAdapter")?;
    adapter.set(CONFIG, config)?;
    let close = py.module("plangraph.keeper.store_decision_close")?;
    close.set("_fetch_row", &py.scoped_callable(&FETCH, config)?)?;
    let context = py
        .module("plangraph.keeper.store_context")?
        .attr("ContextMixin")?;
    super::wrap(py, &context, "_premise_context", &PREMISE)
}

/// Bare item names and cited IDs can overlap across projects and can precede item creation.
/// Apply the native row's project scope before its staleness facts reach a claim or ready check.
unsafe extern "C" fn premise(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let (owner, item, inputs) = (args.tuple_at(0)?, args.tuple_at(1)?, args.tuple_at(2)?);
        let adapter = owner.method("_adapter", &[&py.text("decisions")?])?;
        let Some(config) = config(&adapter)? else {
            return original.forward_keywords(&args, std::ptr::null_mut());
        };
        let project = item.method("__getitem__", &[&py.text("project")?])?;
        let projection = premise_projection(py, &config, &inputs, &project)?;
        let adjusted = projection.tuple_at(0)?;
        let foreign = projection.tuple_at(1)?;
        let args = py.arguments(&[&owner, &item, &adjusted])?;
        let Some(reply) = original.forward_keywords(&args, std::ptr::null_mut())? else {
            return Ok(None);
        };
        let mut context: Value = reply.decode_json()?;
        if foreign.truth()? {
            let newer = context["newer_decisions"]
                .as_array_mut()
                .ok_or("premise context has no newer decisions list")?;
            let mut retained = Vec::with_capacity(newer.len());
            for id in newer.drain(..) {
                if !foreign.method("__contains__", &[&py.json(&id)?])?.truth()? {
                    retained.push(id);
                }
            }
            *newer = retained;
        }
        py.json(&context).map(Some)
    })
}

#[derive(Deserialize)]
struct ScopedRow {
    id: String,
    project: String,
    line: String,
    projects: Vec<String>,
}

/// Read authenticated provenance once for the shared inputs that serve a claim or ready request.
fn premise_scopes<'py>(
    py: &'py Python,
    config: &Object<'py>,
    inputs: &Object<'py>,
) -> Result<Object<'py>> {
    let key = py.text("_native_premise_scopes")?;
    let cached = inputs.method("get", &[&key])?;
    if cached.truth()? {
        return Ok(cached);
    }
    let encoded: String = with_connection(py, config, |conn| {
        store::select(py, &conn,
            "SELECT COALESCE(json_agg(json_build_object('id','D-' || d.id,'project',d.project,
                'line',d.line,'projects',CASE WHEN p.role='l1' THEN p.projects::json ELSE '[]'::json END)),'[]')::text
             FROM decision_rows d LEFT JOIN principals p ON p.name=d.recorded_by
             WHERE d.id IS NOT NULL AND d.kind<>'carried' AND p.role IS DISTINCT FROM 'router'",
            &[],
        )
    })?;
    let encoded = py.text(&encoded)?;
    inputs.method("__setitem__", &[&key, &encoded])?;
    Ok(encoded)
}

/// Keep the item's view beside its shared input book and leave that original book intact.
fn premise_projection<'py>(
    py: &'py Python,
    config: &Object<'py>,
    inputs: &Object<'py>,
    project: &Object<'py>,
) -> Result<Object<'py>> {
    let key = py.arguments(&[&py.text("_native_premise_projection")?, project])?;
    let cached = inputs.method("get", &[&key])?;
    if cached.truth()? {
        return Ok(cached);
    }
    let encoded = premise_scopes(py, config, inputs)?;
    let scopes: Vec<ScopedRow> =
        serde_json::from_str(&py.decode(&encoded)?).map_err(|error| error.to_string())?;
    let book = inputs.method("__getitem__", &[&py.text("book")?])?;
    let project_name = py.decode(project)?;
    let (book, foreign) = project_premises(py, &book, &scopes, &project_name)?;
    let adjusted = py.dict()?;
    adjusted.method("__setitem__", &[&py.text("book")?, &book])?;
    let clock = py.text("clock")?;
    adjusted.method(
        "__setitem__",
        &[&clock, &inputs.method("__getitem__", &[&clock])?],
    )?;
    let projection = py.arguments(&[&adjusted, &foreign])?;
    inputs.method("__setitem__", &[&key, &projection])?;
    Ok(projection)
}

/// Choose from all applicable retirements before the normal citation and confirmation checks.
fn project_premises<'py>(
    py: &'py Python,
    book: &Object<'py>,
    scopes: &[ScopedRow],
    project: &str,
) -> Result<(Object<'py>, Object<'py>)> {
    if scopes.is_empty() {
        return Ok((book.method("copy", &[])?, py.dict()?));
    }
    let rows: BTreeMap<String, Vec<String>> = book
        .method("__getitem__", &[&py.text("rows")?])?
        .decode_json()?;
    let scopes: BTreeMap<_, _> = scopes.iter().map(|row| (row.id.as_str(), row)).collect();
    let parser = py.module("plangraph.keeper.evidence_decisions")?;
    let parse = |rows: &Object<'py>| -> Result<BTreeMap<String, String>> {
        parser.method("superseded_map", &[rows])?.decode_json()
    };
    let mut protected = BTreeMap::new();
    let mut scoped = Vec::new();
    let mut foreign = BTreeMap::new();
    for (id, lines) in &rows {
        for line in lines {
            if let Some(row) = scopes.get(id.as_str()).filter(|row| row.line == *line) {
                let local = names(&row.project).any(|name| name == project);
                if !local {
                    foreign.insert(id, true);
                }
                scoped.push((id, line, *row, local));
            } else {
                protected.entry(id).or_insert_with(Vec::new).push(line);
            }
        }
    }
    // The legacy parser seeds self-retirement markers before comparing later rows.
    let mut protected: Vec<_> = protected.into_iter().collect();
    protected.sort_unstable_by_key(|(id, _)| (id.len(), *id));
    let protected = py
        .module("builtins")?
        .method("dict", &[&py.json(&protected)?])?;
    let mut retired = parse(&protected)?;
    for (id, line, row, local) in scoped {
        for (old, new) in parse(&py.json(&BTreeMap::from([(id, [line])]))?)? {
            // A scoped writer may retire a decision in another project it serves.
            let target_is_local = rows
                .get(&old)
                .and_then(|lines| match lines.as_slice() {
                    [line] => crate::decision_ledger::row_cells(line),
                    _ => None,
                })
                .is_some_and(|(_, scope)| {
                    names(scope).any(|name| name == project)
                        && names(scope)
                            .all(|name| row.projects.iter().any(|allowed| allowed == name))
                });
            if (local || target_is_local)
                && retired
                    .get(&old)
                    .is_none_or(|previous| (previous.len(), previous) < (new.len(), &new))
            {
                retired.insert(old, new);
            }
        }
    }
    let adjusted = book.method("copy", &[])?;
    adjusted.method(
        "__setitem__",
        &[&py.text("superseded")?, &py.json(&retired)?],
    )?;
    Ok((adjusted, py.json(&foreign)?))
}

/// Get this adapter's configured ledger connection information.
pub(super) fn config<'py>(adapter: &Object<'py>) -> Result<Option<Object<'py>>> {
    let config = adapter.attr_or_none(CONFIG)?;
    Ok(config.truth()?.then_some(config))
}

/// Stable request and cache stamp for a particular version of the ledger.
pub(super) fn stamp(head: &store::Head) -> String {
    format!("keeper:{}:{}", head.import_id.unwrap_or(0), head.seq)
}

struct Cache {
    namespace: String,
    head: String,
    document: String,
}
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// Use the request's connection while its lock is held, or use an independent committed read.
pub(super) fn document<'py>(
    py: &'py Python,
    config: &Object<'py>,
) -> Result<(String, Object<'py>)> {
    with_connection(py, config, |conn| {
        let head = store::head(py, &conn)?;
        Ok((stamp(&head), cached_document(py, config, &conn, &head)?))
    })
}

/// Both close readers share a document at the exact head read on their connection.
fn cached_document<'py>(
    py: &'py Python,
    config: &Object<'py>,
    conn: &Object<'py>,
    head: &store::Head,
) -> Result<Object<'py>> {
    let path = config.attr("path")?;
    let namespace = py.decode(&py.module("builtins")?.method("str", &[&path])?)?;
    let at = stamp(head);
    let cached = CACHE
        .lock()
        .map_err(|_| "decision cache poisoned")?
        .as_ref()
        .filter(|cached| cached.namespace == namespace && cached.head == at)
        .map(|cached| cached.document.clone());
    let text = match cached {
        Some(text) => text,
        None => {
            let text = store::document(py, conn, head)?;
            *CACHE.lock().map_err(|_| "decision cache poisoned")? = Some(Cache {
                namespace,
                head: at,
                document: text.clone(),
            });
            text
        }
    };
    py.text(&text)
}

/// Select a connection with the same lock and snapshot guarantees for both callers.
fn with_connection<'py, T>(
    py: &'py Python,
    config: &Object<'py>,
    load: impl FnOnce(Object<'py>) -> Result<T>,
) -> Result<T> {
    if let Some(conn) = request_connection(py)? {
        load(conn)
    } else {
        py.with(&connection(py, config)?, load)
    }
}

/// An unlocked request and an outside-request operation must not borrow Store.conn.
fn request_connection(py: &Python) -> Result<Option<Object<'_>>> {
    let address = HANDLER.get();
    if address == 0 {
        return Ok(None);
    }
    let timer = py
        .module("plangraph.keeper.timing")?
        .attr("_request_timer")?
        .method("get", &[])?;
    if !timer.truth()? || !timer.attr("lock")?.truth()? {
        return Ok(None);
    }
    // The enclosing handler call owns the server and store until the request finishes.
    unsafe { (py.0.incref)(address as Raw) };
    let handler = py.object(address as Raw, "decision request handler")?;
    Ok(Some(handler.attr("server")?.attr("store")?.attr("conn")?))
}

/// Read direct-close evidence by id and name the append sequence or the import as its proof.
unsafe extern "C" fn fetch(config: Raw, args: Raw) -> Raw {
    invoke(config, args, |py, config, args| {
        let decision = py.decode(&args.tuple_at(1)?)?;
        let result = with_connection(py, &config, |conn| {
            let position = store::head(py, &conn)?;
            let doc = cached_document(py, &config, &conn, &position)?;
            let module = py.module("plangraph.keeper.evidence_decisions")?;
            let rows: std::collections::BTreeMap<String, Vec<String>> =
                module.method("parse_rows", &[&doc])?.decode_json()?;
            let Some(id) = decision
                .strip_prefix("D-")
                .and_then(|n| n.parse::<i64>().ok())
            else {
                return Ok(None);
            };
            let Some([line]) = rows.get(&format!("D-{id}")).map(Vec::as_slice) else {
                return Ok(None);
            };
            let seq: Option<i64> = store::select(
                py,
                &conn,
                "SELECT COALESCE(
                (SELECT to_json(seq)::text FROM decision_rows WHERE id=? AND seq<=?),'null')",
                &[&py.int(id)?, &py.int(position.seq)?],
            )?;
            let read_from = match seq {
                Some(seq) => format!("keeper:{seq}"),
                None => format!(
                    "import:{}",
                    position.import_id.ok_or("decision import missing")?
                ),
            };
            Ok(Some((read_from, line.clone(), stamp(&position))))
        });
        match result {
            Ok(Some((from, line, head))) => {
                scoped(|scope| {
                    scope.head.get_or_insert(head);
                    scope.used |= scope.armed;
                });
                Ok(Some(py.arguments(&[&py.text(&from)?, &py.text(&line)?])?))
            }
            Ok(None) => refused(
                py,
                "evidence_unverified",
                "decision row missing or duplicated in Keeper",
            ),
            Err(_) => refused(
                py,
                "evidence_unverified",
                "could not read the Keeper decision document",
            ),
        }
    })
}

#[cfg(all(test, unix))]
#[test]
/// Use one authority lookup across project projections and keep the newest applicable proof.
fn premise_inputs_share_authority_without_sharing_project_effects() {
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
    use serde_json::json;

    let Some(py) = interpreter_for(
        module_path!(),
        "premise_inputs_share_authority_without_sharing_project_effects",
    ) else {
        return;
    };
    let protected = "| D-11 | other | withdraws D-10 | router | |";
    let foreign = "| D-12 | demo | withdraws D-10 | fixture | |";
    let rows = json!({
        "D-10":["| D-10 | demo | premise | fixture | |"],
        "D-11":[protected], "D-12":[foreign],
        "D-90":["| D-90 | other | WITHDRAWN by D-120 | fixture | |"],
        "D-100":["| D-100 | other | withdraws D-90 | fixture | |"]
    });
    let scopes = json!([{"id":"D-12","line":foreign,"project":"demo","projects":["demo"]}]);
    let inputs = py
        .json(&json!({
            "book":{"rows":rows,"superseded":{"D-10":"D-12"}},
            "clock":{},
            "_native_premise_scopes":scopes.to_string()
        }))
        .unwrap();
    // The fixture has no database configuration. Both project views must use the shared lookup.
    let config = py.dict().unwrap();
    for (project, newest, foreign) in [("demo", "D-12", false), ("other", "D-11", true)] {
        let projection =
            premise_projection(&py, &config, &inputs, &py.text(project).unwrap()).unwrap();
        let scoped: Value = projection.tuple_at(0).unwrap().decode_json().unwrap();
        assert_eq!(scoped["book"]["superseded"]["D-10"], newest);
        assert_eq!(scoped["book"]["superseded"]["D-90"], "D-120");
        let excluded: Value = projection.tuple_at(1).unwrap().decode_json().unwrap();
        assert_eq!(excluded.get("D-12").is_some(), foreign);
    }
}
