//! Authenticated native import, append and export routes for the decision ledger.
mod authority;
mod import;
pub(in crate::keeper_policy::refresh_preview) mod store;
#[cfg(all(test, unix))]
mod tests;

use self::store::{document, head, installed, select, since, transaction};
use super::super::decision_row::DecisionRowViews;
use super::{
    batch::{invoke, keywords, method},
    claim::spec_gate::{bind_write_route, keeper},
    delivery::refused,
    MethodDef, Object, Python, Raw, Result,
};
use crate::decision_ledger::{physical_body, row_cells, DecisionLog};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};

static IMPORT: MethodDef = method(c"native_decision_import", import::receive);
static WRITE: MethodDef = method(c"native_decision_append", append);
static READ: MethodDef = keywords(c"native_decision_export", read);

struct ValidatedPage {
    namespace: String,
    head: store::Head,
    can_extend: bool,
    hidden: Option<Arc<BTreeSet<i64>>>,
}

struct DecisionPage {
    rows: Vec<store::Entry>,
    hidden: Option<Arc<BTreeSet<i64>>>,
}

static VALIDATED_PAGE: Mutex<Option<ValidatedPage>> = Mutex::new(None);

/// Install the ledger routes on the same authentication boundary as existing native verbs.
pub(super) fn install(py: &Python, config: &Object<'_>) -> Result<()> {
    bind_write_route(py, "decision_import", &IMPORT, config)?;
    bind_write_route(py, "decision_rows", &WRITE, config)?;
    let api = py.module("plangraph.keeper.api")?;
    let verb = py.text("decision_document")?;
    api.attr("_READ_VERBS")?.method("add", &[&verb])?;
    let committed = api
        .attr("_COMMITTED_READS")?
        .method("union", &[&py.arguments(&[&verb])?])?;
    api.set("_COMMITTED_READS", &committed)?;
    py.bind_method(&api.attr("KeeperHandler")?, "_read", &READ)
}

/// Read the configured source, failing closed on an invalid setting.
pub(in crate::keeper_policy::refresh_preview) fn source(
    py: &Python,
    config: &Object<'_>,
) -> Result<String> {
    let source = config
        .attr("_data")?
        .method("get", &[&py.text("decision_source")?, &py.text("log")?])?;
    let source = py
        .decode(&source)
        .map_err(|_| "decision_source must be log or keeper")?;
    if !["log", "keeper"].contains(&source.as_str()) {
        return Err("decision_source must be log or keeper".into());
    }
    Ok(source)
}

/// Open the database using the same configuration and read-only projection as the daemon.
pub(in crate::keeper_policy::refresh_preview) fn connection<'py>(
    py: &'py Python,
    config: &Object<'py>,
) -> Result<Object<'py>> {
    let options = config.attr("db_options")?;
    let none = py.module("builtins")?.attr("None")?;
    let schema = options.method("get", &[&py.text("schema")?, &none])?;
    let dsn = options.method("get", &[&py.text("dsn")?, &none])?;
    py.module("plangraph.keeper.db")?
        .attr("read_transaction")?
        .call(
            &[&config.attr("db")?],
            &[("schema", &schema), ("dsn", &dsn)],
        )
}

/// True when every known Keeper project is in scope.
fn all_projects(
    py: &Python,
    config: &Object<'_>,
    conn: &Object<'_>,
    projects: &[String],
) -> Result<bool> {
    let stored: Vec<String> = select(
        py,
        conn,
        "SELECT COALESCE(json_agg(DISTINCT project),'[]')::text FROM items",
        &[],
    )?;
    let configured: Vec<String> = py
        .module("builtins")?
        .method("list", &[&config.attr("repos")?])?
        .decode_json()?;
    Ok(!projects.is_empty()
        && stored
            .iter()
            .chain(configured.iter().filter(|p| p.as_str() != "decisions"))
            .all(|project| projects.contains(project)))
}

/// Split project cells using the delimiters of historical decision rows.
pub(super) fn names(cell: &str) -> impl Iterator<Item = &str> {
    cell.split(|ch: char| ch.is_whitespace() || [',', '+', '/'].contains(&ch))
        .filter(|name| !name.is_empty())
}

/// Every named project must come from the principal's authenticated scope.
fn visible(cell: &str, projects: &[String]) -> bool {
    !cell.trim().is_empty()
        && names(cell).count() > 0
        && names(cell).all(|name| projects.iter().any(|scope| scope == name))
}

/// Reject embedded logical lines when exporting one physical line in a scoped view.
fn scoped_row(line: &str, projects: &[String]) -> bool {
    !line.contains([
        '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
    ]) && row_cells(line).is_some_and(|(_, project)| visible(project, projects))
}

/// Report a broken document through the Keeper refusal contract.
fn checked_log<'a>(py: &Python, text: &'a str) -> Result<Option<DecisionLog<'a>>> {
    match DecisionLog::parse(text) {
        Ok(log) => Ok(Some(log)),
        Err(reason) => {
            refused(py, "unavailable", &reason)?;
            Ok(None)
        }
    }
}

/// Call into the Keeper's own role gate without replacing its exception.
fn gate(py: &Python, store: &Object<'_>, principal: &Object<'_>, read: bool) -> Result<bool> {
    let router = py.text("router")?;
    let l1 = py.text("l1")?;
    let spawner = py.text("spawner")?;
    let mut roles = vec![principal, &router, &l1];
    if read {
        roles.push(&spawner);
    }
    Ok(keeper(store, "_require_role", &roles)?.is_some())
}

/// Append only after checking the caller, the source and the row on the write connection.
unsafe extern "C" fn append(config: Raw, args: Raw) -> Raw {
    invoke(config, args, |py, config, args| {
        let (store, principal) = (args.tuple_at(0)?, args.tuple_at(1)?);
        let input: Value = args.tuple_at(2)?.decode_json()?;
        let router = py.decode(&principal.attr("role")?)? == "router";
        let projects: Vec<String> = principal.attr("projects")?.decode_json()?;
        let actor = py.decode(&principal.attr("name")?)?;
        transaction(py, &store, &principal, "decision_rows", |conn| {
            if !gate(py, &store, &principal, false)? {
                return Ok(None);
            }
            let Ok(row) = serde_json::from_value::<authority::Row>(input) else {
                return refused(
                    py,
                    "validation",
                    "expected project, by, text, why and kind; recorded_by is reserved",
                );
            };
            if !installed(py, conn)? {
                return refused(py, "unavailable", "decision ledger migration required");
            }
            if source(py, &config)? != "keeper" {
                return refused(
                    py,
                    "conflict",
                    "decision rows require decision_source=keeper",
                );
            }
            if (!router || !projects.is_empty()) && !visible(&row.project, &projects) {
                return refused(
                    py,
                    "forbidden",
                    if router {
                        "The principal must have access to every requested project."
                    } else {
                        "Only the router may record decisions outside the writer's project scope."
                    },
                );
            }
            authority::append(py, conn, row, &actor, router, &projects)
        })
    })
}

/// Serve a stable document, a position, or rows following a position.
unsafe extern "C" fn read(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if py.decode(&args.tuple_at(1)?)? != "decision_document" {
            return original.forward_keywords_then(&args, kwargs, || Ok(()));
        }
        let handler = args.tuple_at(0)?;
        let query = args.tuple_at(3)?;
        let principal = args.tuple_at(4)?;
        let server = handler.attr("server")?;
        let config = server.attr("config")?;
        let key = py.text("store")?;
        let committed = if kwargs.is_null() {
            std::ptr::null_mut()
        } else {
            unsafe { (py.0.dict_item)(kwargs, key.value) }
        };
        if committed.is_null() {
            return refused(
                py,
                "unavailable",
                "decision ledger needs a committed read connection",
            );
        }
        unsafe { (py.0.incref)(committed) };
        let store = py.object(committed, "committed decision reader")?;
        if !gate(py, &store, &principal, true)? {
            return Ok(None);
        }
        let conn = store.attr("conn")?;
        let result = (|| {
            if !installed(py, &conn)? {
                return refused(py, "unavailable", "decision ledger migration required");
            }
            let position = head(py, &conn)?;
            let role = py.decode(&principal.attr("role")?)?;
            let projects: Vec<String> = principal.attr("projects")?.decode_json()?;
            let full = role != "l1" || all_projects(py, &config, &conn, &projects)?;
            let mut result = json!({"source":source(py,&config)?, "import_id":position.import_id,
            "seq":position.seq, "withheld":0, "partial":!full});
            let archive = handler.method("_one", &[&query, &py.text("verified_receipt")?])?;
            if archive.truth()? {
                if role != "router" || !full {
                    return refused(
                        py,
                        "forbidden",
                        "only the router can archive a verified decision receipt",
                    );
                }
                let Some(import_id) = position.import_id else {
                    return refused(py, "not_found", "there is no verified decision receipt");
                };
                let receipt = store::import_receipt(py, &conn, import_id)?;
                let at = store::Head {
                    import_id: Some(import_id),
                    seq: receipt.highest_seq,
                };
                let bytes = document(py, &conn, &at)?;
                if crate::decision_ledger::digest(bytes.as_bytes()) != receipt.blob_sha256
                    || crate::decision_ledger::log_text(bytes.as_bytes()).is_err()
                {
                    return refused(
                        py,
                        "conflict",
                        "archived bytes differ from the verified decision receipt",
                    );
                }
                result["archived_document"] = json!(bytes);
                result["blob_sha256"] = json!(receipt.blob_sha256);
                result["seq"] = json!(at.seq);
                return Ok(Some(py.arguments(&[
                    &py.json(&result)?,
                    &py.module("builtins")?.attr("False")?,
                ])?));
            }
            let router_ref = handler.method("_one", &[&query, &py.text("router_decision")?])?;
            if router_ref.truth()? {
                let reference = py.decode(&router_ref)?;
                let permitted = if full {
                    let Some(found) = protected_decision(py, &conn, &position, &reference)? else {
                        return Ok(None);
                    };
                    found
                } else {
                    false
                };
                result["router_decision"] = json!(permitted);
                return Ok(Some(py.arguments(&[
                    &py.json(&result)?,
                    &py.module("builtins")?.attr("False")?,
                ])?));
            }
            let head_only = handler.method("_one", &[&query, &py.text("head")?])?;
            let since_seq = handler.method("_one", &[&query, &py.text("since")?])?;
            if full
                && handler
                    .method("_one", &[&query, &py.text("router_gos")?])?
                    .truth()?
            {
                let gos: Vec<String> = select(
                    py,
                    &conn,
                    "SELECT COALESCE(json_agg('D-' || d.id),'[]')::text
                    FROM decision_rows d JOIN principals p ON p.name=d.recorded_by
                    WHERE d.seq<=? AND d.kind='go' AND p.role='router'",
                    &[&py.int(position.seq)?],
                )?;
                result["router_gos"] = json!(gos);
            }
            if head_only.truth()? {
                let (commit, imported_through): (Option<String>, i64) = select(
                    py,
                    &conn,
                    "SELECT json_build_array(
                    (SELECT commit_sha FROM decision_imports WHERE id=?),
                    COALESCE((SELECT highest_seq FROM decision_imports WHERE id=?),0)
                )::text",
                    &[
                        &py.int(position.import_id.unwrap_or(0))?,
                        &py.int(position.import_id.unwrap_or(0))?,
                    ],
                )?;
                result["import_commit"] = json!(commit);
                result["switch_seq"] = json!(imported_through);
            }
            let mut withheld = 0;
            let mut allowed = |line: &str, is_prose: bool| {
                if full {
                    return true;
                }
                if !is_prose || !scoped_row(line, &projects) {
                    withheld += usize::from(line.starts_with("| D-"));
                    return false;
                }
                true
            };
            if since_seq.truth()? {
                let Ok(first) = py.decode(&since_seq)?.parse::<i64>() else {
                    return refused(
                        py,
                        "validation",
                        "since must be a nonnegative decision sequence",
                    );
                };
                if first < 0 {
                    return refused(
                        py,
                        "validation",
                        "since must be a nonnegative decision sequence",
                    );
                }
                let Some(mut page) = validated_since(py, &config, &conn, &position, first, !full)?
                else {
                    return Ok(None);
                };
                page.rows.retain(|row| {
                    let visible = page
                        .hidden
                        .as_ref()
                        .is_none_or(|hidden| !hidden.contains(&row.seq));
                    allowed(&row.line, visible)
                });
                result["rows"] = json!(page.rows);
            } else if !full || !head_only.truth()? {
                let whole = document(py, &conn, &position)?;
                let Some(log) = checked_log(py, &whole)? else {
                    return Ok(None);
                };
                let scoped = if full {
                    whole
                } else {
                    log.shared_physical_lines()
                        .filter_map(|(segment, prose)| {
                            allowed(physical_body(segment), prose).then_some(segment)
                        })
                        .collect()
                };
                if !head_only.truth()? {
                    result["document"] = json!(scoped);
                }
            }
            result["withheld"] = json!(withheld);
            Ok(Some(py.arguments(&[
                &py.json(&result)?,
                &py.module("builtins")?.attr("False")?,
            ])?))
        })();
        store::recover_loss(py, &conn, result)
    })
}

/// Reuse committed validation for the same import and single-line appends at its fixed boundary.
fn validated_since(
    py: &Python,
    config: &Object<'_>,
    conn: &Object<'_>,
    position: &store::Head,
    first: i64,
    scoped: bool,
) -> Result<Option<DecisionPage>> {
    let path = config.attr("path")?;
    let namespace = py.decode(&py.module("builtins")?.method("str", &[&path])?)?;
    let cached = VALIDATED_PAGE
        .lock()
        .map_err(|_| "decision page cache poisoned")?
        .as_ref()
        .filter(|cached| {
            cached.namespace == namespace
                && cached.head.import_id == position.import_id
                && (!scoped || cached.hidden.is_some())
        })
        .map(|cached| (cached.head.seq, cached.can_extend, cached.hidden.clone()));
    let start = match &cached {
        Some((seq, true, _)) if *seq < position.seq => first.min(*seq),
        _ => first,
    };
    let mut rows = since(py, conn, start, position.seq)?;
    let (can_extend, hidden) = match cached {
        Some((seq, can_extend, hidden)) if seq == position.seq => (can_extend, hidden),
        Some((seq, true, hidden))
            if seq < position.seq
                && rows.iter().filter(|row| row.seq > seq).all(|row| {
                    row_cells(&row.line).is_some()
                        && pg_worker_core::review_split::decision_segments(&row.line).next()
                            == Some((&row.line[..], &row.line[..]))
                }) =>
        {
            (true, hidden)
        }
        _ => {
            let (whole, boundary) = store::document_with_boundary(py, conn, position)?;
            let Some(log) = checked_log(py, &whole)? else {
                return Ok(None);
            };
            let hidden = if scoped {
                let all = since(py, conn, 0, position.seq)?;
                Some(Arc::new(store::hidden_appends(&log, boundary, &all)))
            } else {
                None
            };
            (store::append_table_headers(&log).is_some(), hidden)
        }
    };
    *VALIDATED_PAGE
        .lock()
        .map_err(|_| "decision page cache poisoned")? = Some(ValidatedPage {
        namespace,
        head: position.clone(),
        can_extend,
        hidden: hidden.clone(),
    });
    rows.retain(|row| row.seq > first);
    Ok(Some(DecisionPage { rows, hidden }))
}

/// A live gate that uses bare decision IDs needs a protected or router-authored row.
fn protected_decision(
    py: &Python,
    conn: &Object<'_>,
    at: &store::Head,
    reference: &str,
) -> Result<Option<bool>> {
    let Some(id) = reference
        .strip_prefix("D-")
        .and_then(|digits| digits.parse::<i64>().ok())
    else {
        return Ok(Some(false));
    };
    let text = document(py, conn, at)?;
    let Some(log) = checked_log(py, &text)? else {
        return Ok(None);
    };
    if crate::decision_ledger::is_retired(&log.authorization_retired(), reference) {
        return Ok(Some(false));
    }
    let adapter = py.module("plangraph.keeper.evidence_decisions")?;
    let views = DecisionRowViews::parse(py, &adapter, &log)?;
    let Ok(line) = views.unique(&format!("D-{id}")) else {
        return Ok(Some(false));
    };
    if line.split('|').nth(1).map(str::trim) != Some(reference) {
        return Ok(Some(false));
    }
    Ok(Some(
        store::provenance(py, conn, id, line)?
            .is_none_or(|(kind, router)| router || kind == "carried"),
    ))
}
