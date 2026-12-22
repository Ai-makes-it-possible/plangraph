//! Write deployed dependencies inside the existing Keeper graph transactions.
use super::super::{
    batch::invoke,
    deployment::{get, installed, put, query, select},
    Object, Python, Raw, Result,
};
use super::{refused, FIELD};
use serde_json::Value;
use std::{cell::RefCell, collections::BTreeSet};

thread_local! {
    static EDIT_EDGES: RefCell<Option<(String, BTreeSet<String>)>> = const { RefCell::new(None) };
}

/// Qualify deployed targets with the same project and aliases as ordinary edges.
fn targets<'py>(
    py: &'py Python,
    store: &Object<'py>,
    raw: &Object<'py>,
    project: &Object<'py>,
) -> Result<Option<BTreeSet<String>>> {
    let Ok(names) = raw.decode_json::<Vec<String>>() else {
        return Ok(None);
    };
    if names.iter().any(|name| name.trim().is_empty()) {
        return Ok(None);
    }
    let mut targets = BTreeSet::new();
    for name in names {
        targets.insert(py.decode(&store.method("_qualify", &[project, &py.text(&name)?])?)?);
    }
    Ok(Some(targets))
}

/// Remove the additive field before frozen definition validation.
pub(super) unsafe extern "C" fn normalise(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let raw = args.tuple_at(1)?;
        let principal = args.tuple_at(2)?;
        if !py
            .module("builtins")?
            .method("isinstance", &[&raw, &py.module("builtins")?.attr("dict")?])?
            .truth()?
            || !raw.method("__contains__", &[&py.text(FIELD)?])?.truth()?
        {
            return original.forward_keywords_then(&args, kwargs, || Ok(()));
        }
        let clean = raw.method("copy", &[])?;
        let required = clean.method("pop", &[&py.text(FIELD)?])?;
        let args = py.arguments(&[&store, &clean, &principal])?;
        let Some(definition) = original.forward_keywords_then(&args, kwargs, || Ok(()))? else {
            return Ok(None);
        };
        let Some(required) = targets(py, &store, &required, &get(py, &definition, "project")?)?
        else {
            return refused(
                py,
                "validation",
                "depends_on_deployed must list dependency keys",
            );
        };
        let ordinary: BTreeSet<String> = get(py, &definition, "depends_on")?.decode_json()?;
        if !required.is_subset(&ordinary) {
            return refused(
                py,
                "validation",
                "depends_on_deployed must be in depends_on",
            );
        }
        if !installed(py, &store)? {
            return refused(py, "unavailable", "deployment schema migration required");
        }
        put(py, &definition, FIELD, &py.json(&required)?)?;
        Ok(Some(definition))
    })
}

/// Persist new edges while the already-validated create transaction is still open.
pub(super) unsafe extern "C" fn insert(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(reply) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let def = args.tuple_at(2)?;
        let store = args.tuple_at(0)?;
        let source = def.method("get", &[&py.text("rehomed_from")?])?;
        let required = if def.method("__contains__", &[&py.text(FIELD)?])?.truth()? {
            get(py, &def, FIELD)?.decode_json()?
        } else if source.truth()? {
            let mut edges = super::requirements(py, &store, false, Some(&source))?;
            edges.remove(&py.decode(&source)?).unwrap_or_default()
        } else {
            BTreeSet::new()
        };
        if !required.is_empty() {
            let key = get(py, &def, "key")?;
            write_edges(py, &store, &key, Some(&required), None)?;
        }
        Ok(Some(reply))
    })
}

/// Scope a deployed-edge edit to the original edit transaction and its definition event.
pub(super) unsafe extern "C" fn edit(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let fields = args.tuple_at(3)?;
        if !py
            .module("builtins")?
            .method(
                "isinstance",
                &[&fields, &py.module("builtins")?.attr("dict")?],
            )?
            .truth()?
            || !fields
                .method("__contains__", &[&py.text(FIELD)?])?
                .truth()?
        {
            return original.forward_keywords_then(&args, kwargs, || Ok(()));
        }
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let key = args.tuple_at(2)?;
        let item = store.method("_item", &[&key])?;
        if !item.truth()? {
            return refused(py, "not_found", "item not found");
        }
        if store
            .attr("_may_manage")?
            .call_preserving_error(&[&principal, &get(py, &item, "project")?], || Ok(()))?
            .is_none()
        {
            return Ok(None);
        }
        let active = matches!(
            py.decode(&get(py, &item, "state")?)?.as_str(),
            "claimed" | "in_review"
        );
        if active {
            let role = py.decode(&principal.attr("role")?)?;
            let audit_role = principal.attr_or_none("audit_role")?;
            if role != "router" || (audit_role.truth()? && py.decode(&audit_role)? != "router") {
                return refused(
                    py,
                    "forbidden",
                    "only the router may edit active deployment requirements",
                );
            }
        }
        let clean = fields.method("copy", &[])?;
        let required = clean.method("pop", &[&py.text(FIELD)?])?;
        let Some(required) = targets(py, &store, &required, &get(py, &item, "project")?)? else {
            return refused(
                py,
                "validation",
                "depends_on_deployed must list dependency keys",
            );
        };
        if !installed(py, &store)? {
            return refused(py, "unavailable", "deployment schema migration required");
        }
        // Active edits use the existing dependency amendment and epoch handling.
        // The priority fast path would otherwise return without a definition event.
        if active
            || (clean.method("__len__", &[])?.decode_json::<usize>()? == 1
                && clean
                    .method("__contains__", &[&py.text("priority")?])?
                    .truth()?)
        {
            clean.method(
                "setdefault",
                &[
                    &py.text("depends_on")?,
                    &py.json(&serde_json::json!({"add":[]}))?,
                ],
            )?;
        }
        let args = py.arguments(&[&store, &principal, &key, &clean, &args.tuple_at(4)?])?;
        let key = py.decode(&key)?;
        let previous = EDIT_EDGES.with(|edit| edit.replace(Some((key, required))));
        original.forward_keywords_then(&args, kwargs, || {
            EDIT_EDGES.with(|edit| edit.replace(previous));
            Ok(())
        })
    })
}

/// Reconcile retained and removed edges against the final graph in the transaction.
pub(super) unsafe extern "C" fn append(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(event) = original.forward_keywords_then(&args, kwargs, || Ok(()))? else {
            return Ok(None);
        };
        if py.decode(&args.tuple_at(3)?)? != "item_defined" {
            return Ok(Some(event));
        }
        let store = args.tuple_at(0)?;
        let key = args.tuple_at(2)?;
        let key_text = py.decode(&key)?;
        let explicit = EDIT_EDGES.with(|edit| {
            edit.borrow()
                .as_ref()
                .filter(|(key, _)| key == &key_text)
                .map(|(_, edges)| edges.clone())
        });
        let payload = args.tuple_at(4)?;
        let fields: Value = payload
            .method("get", &[&py.text("fields")?])?
            .decode_json()?;
        let dep_edit = fields
            .as_array()
            .is_some_and(|fields| fields.iter().any(|field| field == "depends_on"));
        if (dep_edit || explicit.is_some()) && installed(py, &store)? {
            if let Some(required) = &explicit {
                let ordinary: BTreeSet<String> = select(
                    py,
                    &store,
                    "SELECT COALESCE(jsonb_agg(dst), '[]'::jsonb)::text FROM edges WHERE src=?",
                    &[&key],
                )?;
                if !required.is_subset(&ordinary) {
                    return refused(
                        py,
                        "validation",
                        "depends_on_deployed must be in final depends_on",
                    );
                }
            }
            write_edges(
                py,
                &store,
                &key,
                explicit.as_ref(),
                Some(&event.tuple_at(0)?),
            )?;
        }
        Ok(Some(event))
    })
}

/// Audit only actual overlay changes next to their legacy event sequence.
fn write_edges<'py>(
    py: &'py Python,
    store: &Object<'py>,
    key: &Object<'py>,
    explicit: Option<&BTreeSet<String>>,
    seq: Option<&Object<'py>>,
) -> Result<()> {
    let value = explicit
        .map(|targets| serde_json::to_string(targets).map_err(|e| e.to_string()))
        .transpose()?;
    let value = match value {
        Some(json) => py.text(&json)?,
        None => py.module("builtins")?.attr("None")?,
    };
    let none = py.module("builtins")?.attr("None")?;
    query(
        py,
        store,
        r#"
        WITH desired AS (SELECT jsonb_array_elements_text(?::jsonb) dst),
        removed AS (
            DELETE FROM keeper_deployed_edges r WHERE src=?
            AND (NOT EXISTS (SELECT 1 FROM edges e WHERE e.src=r.src AND e.dst=r.dst)
                 OR (?::jsonb IS NOT NULL AND NOT EXISTS (SELECT 1 FROM desired d WHERE d.dst=r.dst)))
            RETURNING dst, 'edge_removed' kind
        ), added AS (
            INSERT INTO keeper_deployed_edges (src,dst) SELECT ?,dst FROM desired
            ON CONFLICT DO NOTHING RETURNING dst, 'edge_required' kind
        )
        INSERT INTO keeper_deployment_audit (key,event_seq,kind,detail)
        SELECT ?, COALESCE(?, (SELECT MAX(seq) FROM events WHERE key=?)), kind,
               jsonb_build_object('target',dst,'required_state','deployed')
        FROM (SELECT * FROM removed UNION ALL SELECT * FROM added) changes"#,
        &[&value, key, &value, key, key, seq.unwrap_or(&none), key],
    )?;
    Ok(())
}
