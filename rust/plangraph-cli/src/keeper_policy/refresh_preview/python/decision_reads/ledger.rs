//! Keeper-backed decision reads, including the closing proof and the local rule file.
use super::super::{
    batch::{invoke, method},
    decision_rows::{connection, source, store},
    delivery::refused,
    MethodDef, Object, Python, Raw, Result,
};
use super::{scoped, wrap, HANDLER};
use std::sync::Mutex;

const CONFIG: &str = "_native_decision_ledger_config";
static RULE: MethodDef = method(c"native_decision_local_rule", rule);
static FETCH: MethodDef = method(c"native_decision_fetch_row", fetch);

/// Bind an adapter's source once to the runtime configuration.
pub(super) fn install(py: &Python, config: &Object<'_>) -> Result<()> {
    if source(py, config)? != "keeper" {
        return Ok(());
    }
    let adapter = py
        .module("plangraph.keeper.evidence_decisions")?
        .attr("DecisionsAdapter")?;
    adapter.set(CONFIG, config)?;
    wrap(py, &adapter, "seat_waiver_cutoff", &RULE)?;
    let close = py.module("plangraph.keeper.store_decision_close")?;
    close.set("_fetch_row", &py.scoped_callable(&FETCH, config)?)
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
    let path = config.attr("path")?;
    let namespace = py.decode(&py.module("builtins")?.method("str", &[&path])?)?;
    let load = |conn: Object<'py>| {
        let head = store::head(py, &conn)?;
        let at = stamp(&head);
        let cached = CACHE
            .lock()
            .map_err(|_| "decision cache poisoned")?
            .as_ref()
            .filter(|cached| cached.namespace == namespace && cached.head == at)
            .map(|cached| cached.document.clone());
        let text = match cached {
            Some(text) => text,
            None => {
                let text = store::document(py, &conn, &head)?;
                *CACHE.lock().map_err(|_| "decision cache poisoned")? = Some(Cache {
                    namespace,
                    head: at.clone(),
                    document: text.clone(),
                });
                text
            }
        };
        Ok((at, py.text(&text)?))
    };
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

/// Read rule 3.37 from the configured local file through the original rule parser.
unsafe extern "C" fn rule(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let adapter = args.tuple_at(0)?;
        let local = py
            .module("plangraph.keeper.evidence_decisions")?
            .attr("DecisionsAdapter")?
            .call(&[&adapter.attr("_path")?], &[])?;
        local.set(CONFIG, &py.module("builtins")?.attr("None")?)?;
        original.call_preserving_error(&[&local], || Ok(()))
    })
}

/// Read direct-close evidence by id and name the append sequence or the import as its proof.
unsafe extern "C" fn fetch(config: Raw, args: Raw) -> Raw {
    invoke(config, args, |py, config, args| {
        let decision = py.decode(&args.tuple_at(1)?)?;
        let result = py.with(&connection(py, &config)?, |conn| {
            let position = store::head(py, &conn)?;
            let doc = store::document(py, &conn, &position)?;
            let module = py.module("plangraph.keeper.evidence_decisions")?;
            let rows: std::collections::BTreeMap<String, Vec<String>> = module
                .method("parse_rows", &[&py.text(&doc)?])?
                .decode_json()?;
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
