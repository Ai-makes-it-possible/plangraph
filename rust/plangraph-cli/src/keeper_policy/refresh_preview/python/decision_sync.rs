//! Finish md-sync's held decision-only closes inside Keeper's own `apply_ops` batch. The added
//! ops are the ordinary verbs, so every check of the store still decides.
use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::decision_sync::{held, planned_notes, reason, with_close, Held};
use guard::{Bound, Checks, Decision};
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[path = "decision_guard.rs"]
mod guard;
#[cfg(test)]
#[path = "decision_sync_tests.rs"]
mod tests;

static APPLY: MethodDef = method(c"native_apply_ops", apply_ops);
const INSTALLED: &str = "_native_decision_sync";

impl Python {
    /// Wrap the batch verb once per interpreter.
    pub(in super::super) fn bind_decision_sync(&self) -> Result<()> {
        let routes = self.module("plangraph.keeper.api_routes")?;
        if !routes.attr_or_none(INSTALLED)?.truth()? {
            let verbs = routes.attr("ROUTER_VERBS")?;
            let name = self.text("apply_ops")?;
            let verb = verbs.method("__getitem__", &[&name])?;
            verbs.method(
                "__setitem__",
                &[&name, &self.scoped_callable(&APPLY, &verb)?],
            )?;
            guard::install(self)?;
            routes.set(INSTALLED, &self.module("builtins")?.attr("True")?)?;
        }
        Ok(())
    }
}

unsafe extern "C" fn apply_ops(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(1)?;
        let body = args.tuple_at(2)?;
        let role: Value = principal.attr("role")?.decode_json()?;
        let input: Value = body.decode_json()?;
        let (Some(ops), true) = (
            input["ops"].as_array(),
            role == "router" && input["batch"] == "md-sync",
        ) else {
            return original.forward_preserving_error(&args, || Ok(()));
        };
        let held = held(ops);
        if held.is_empty() {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let store = args.tuple_at(0)?;
        let need = args.tuple_at(3)?;
        let Some((mut adds, mut bound, mut warnings)) = prepare(py, &store, ops, &held)? else {
            return Ok(None);
        };
        let call = |ops: &[Value], dry: bool| -> Result<Option<Object<'_>>> {
            let mut input = input.clone();
            input["ops"] = json!(ops);
            if dry {
                input["dry_run"] = json!(true);
            }
            original
                .call_preserving_error(&[&store, &principal, &py.json(&input)?, &need], || Ok(()))
        };
        loop {
            let _checks = Checks::of(std::mem::take(&mut bound));
            // Try the closes first: a refused one must leave md-sync's own batch as it was.
            let dry = adds.is_empty() || call(&with_close(ops, &adds).0, true)?.is_some();
            let (sent, added) = with_close(ops, &adds);
            let reply = if dry { call(&sent, false)? } else { None };
            if let Some(reply) = reply {
                warnings.extend(adds.iter().map(|(entry, note)| closed(entry, note)));
                return report(py, &reply, &added, ops.len(), warnings).map(Some);
            }
            if adds.is_empty() {
                return Ok(None);
            }
            let Some(error) = py.take_refusal()? else {
                return Ok(None);
            };
            let error = error.lines().next().unwrap_or_default();
            bound = Checks::take();
            match adds.iter().position(|(entry, _)| names(error, &entry.key)) {
                Some(index) => {
                    let key = &adds.remove(index).0.key;
                    bound.retain(|one| one.key != *key);
                    warnings.push(stays(key, error));
                }
                None => {
                    bound.clear();
                    for (entry, _) in adds.drain(..) {
                        warnings.push(stays(&entry.key, error));
                    }
                }
            }
        }
    })
}

/// Whether a numbered refusal line names this item.
fn names(error: &str, key: &str) -> bool {
    error
        .split_whitespace()
        .any(|word| word.strip_suffix(':').is_some_and(|word| word == key))
}

fn stays(key: &str, why: &str) -> String {
    format!("{key} stays in review: {why}")
}

/// The line that md-sync logs for an item this pass closed.
fn closed(entry: &Held, note: &str) -> String {
    let reason = note.lines().last().unwrap_or_default();
    format!("{} closed on {}: {reason}", entry.key, entry.decision)
}

type Prepared<'a> = (Vec<(&'a Held, String)>, Vec<Bound>, Vec<String>);

/// What the store says about one held item, before the decision row is read.
enum Assessed {
    Nothing,
    Stays(String),
    NeedsRow {
        item: Value,
        code: String,
        base: String,
        expected: String,
    },
}

/// Read what each held item needs. The fetch releases the request lock, so it comes first: every
/// item and row that a close is built from is read after it. `None` leaves a Python error pending.
fn prepare<'a>(
    py: &Python,
    store: &Object<'_>,
    ops: &[Value],
    held: &'a [Held],
) -> Result<Option<Prepared<'a>>> {
    let log: String = py
        .module("plangraph.keeper.store_decision_close")?
        .attr("LOG_PATH")?
        .decode_json()?;
    let mut fetched = None;
    for entry in held {
        let Some(assessed) = assess(py, store, ops, entry)? else {
            return Ok(None);
        };
        if let Assessed::NeedsRow { item, .. } = assessed {
            let now = store.method("now", &[])?;
            let context = store.method("_ctx", &[&py.json(&item)?, &now])?;
            let name = py.text("decisions")?;
            let path: Option<String> = context
                .attr("git")?
                .method("repo_path", &[&name])?
                .decode_json()?;
            let manager = py
                .module("plangraph.keeper.timing")?
                .method("outside_request_lock", &[])?;
            fetched = Some(match path {
                None => Err("evidence_unverified: decisions repository is not configured"),
                Some(path) if py.with(&manager, |_| Ok(py.native(|| guard::fetch(&path))))? => {
                    Ok(path)
                }
                Some(_) => Err("evidence_unverified: decisions origin/main fetch failed"),
            });
            break;
        }
    }
    let (mut adds, mut bound, mut warnings) = (Vec::new(), Vec::new(), Vec::new());
    for entry in held {
        let Some(assessed) = assess(py, store, ops, entry)? else {
            return Ok(None);
        };
        let (code, base, expected) = match assessed {
            Assessed::Nothing => continue,
            Assessed::Stays(why) => {
                warnings.push(stays(&entry.key, &why));
                continue;
            }
            Assessed::NeedsRow {
                code,
                base,
                expected,
                ..
            } => (code, base, expected),
        };
        let decision = match &fetched {
            Some(Ok(repo)) => protected_row(py, repo, &log, entry)?,
            Some(Err(why)) => Err((*why).to_owned()),
            None => Err(format!("{code}: the item changed during this pass")),
        };
        let (decision, cell) = match decision {
            Ok(found) => found,
            Err(why) => {
                warnings.push(stays(&entry.key, &why));
                continue;
            }
        };
        let Some(reason) = reason(&cell) else {
            warnings.push(stays(
                &entry.key,
                &format!(
                    "{code}: row {} on origin/main gives no 'no deploy needed: <reason>' line",
                    entry.decision
                ),
            ));
            continue;
        };
        let line = format!("no deploy needed: {reason} ({})", entry.decision);
        let note = if base.is_empty() {
            line
        } else {
            format!("{base}\n{line}")
        };
        let cap: usize = py
            .module("plangraph.keeper.note_fold")?
            .attr("NOTE_CAP")?
            .decode_json()?;
        if note.chars().count() > cap {
            let why = format!("{code}: the note has no room for the reason");
            warnings.push(stays(&entry.key, &why));
            continue;
        }
        bound.push(Bound {
            key: entry.key.clone(),
            note: note.clone(),
            expected,
            decision,
        });
        adds.push((entry, note));
    }
    Ok(Some((adds, bound, warnings)))
}

/// Judge the stored item alone. `None` leaves the read's Python error pending.
fn assess(
    py: &Python,
    store: &Object<'_>,
    ops: &[Value],
    entry: &Held,
) -> Result<Option<Assessed>> {
    let key = py.text(&entry.key)?;
    let Some(row) = store
        .attr("_item")?
        .call_preserving_error(&[&key], || Ok(()))?
    else {
        return Ok(None);
    };
    let mut item: Value = row.decode_json()?;
    if item.is_null() {
        return Ok(Some(Assessed::Nothing));
    }
    // Only what was declared before this batch counts: md-sync may rewrite kinds and tier itself.
    let declared = item["kind"] != "operator_task"
        && item["state"] == "open"
        && item["review_tier"] == "none"
        && item["evidence_kinds"]
            .as_array()
            .is_some_and(|kinds| kinds.iter().all(|k| k == "decision" || k == "any"));
    if !declared {
        return Ok(Some(Assessed::Stays(format!(
            "not a declared decision-only item (review_tier {}, evidence_kinds {})",
            item["review_tier"].as_str().unwrap_or("unset"),
            item["evidence_kinds"]
        ))));
    }
    let stored = item["note"].as_str().unwrap_or_default().to_owned();
    let (planned, before) = planned_notes(ops, entry);
    let base = planned.map_or_else(|| stored.clone(), str::to_owned);
    let expected = before.map_or(stored, str::to_owned);
    item["note"] = json!(base);
    let evidence = py.module("plangraph.keeper.evidence_types")?;
    let status: Option<String> = evidence
        .method(
            "live_evidence_status",
            &[&py.json(&item)?, &py.json(&json!([]))?],
        )?
        .decode_json()?;
    let Some(code) = status else {
        return Ok(Some(Assessed::Nothing));
    };
    if evidence
        .method("has_live_clause", &[&py.json(&item)?])?
        .truth()?
    {
        return Ok(Some(Assessed::Stays(format!(
            "{code}: its Live: clause needs a deploy evidence row"
        ))));
    }
    Ok(Some(Assessed::NeedsRow {
        item,
        code,
        base,
        expected,
    }))
}

/// The unique row on the protected `origin/main` and its decision cell, when a router wrote it
/// and it closes this item by a bare token.
fn protected_row(
    py: &Python,
    repo: &str,
    log: &str,
    entry: &Held,
) -> Result<std::result::Result<(Decision, String), String>> {
    let row = match py.native(|| guard::row(repo, log, &entry.decision)) {
        Ok(row) => row,
        Err(why) => return Ok(Err(why)),
    };
    let decisions = py.module("plangraph.keeper.evidence_decisions")?;
    let cell = decisions.method("_decision_cell", &[&py.text(&row)?])?;
    let scope: Value = decisions
        .method("close_commit_scope", &[&cell])?
        .decode_json()?;
    let router = row
        .split('|')
        .nth(4)
        .map(str::to_lowercase)
        .is_some_and(|by| {
            by.contains("router")
                || by.match_indices("routing-").any(|(at, prefix)| {
                    by[at + prefix.len()..].starts_with(|c: char| c.is_ascii_digit())
                })
        });
    if !router || scope.get(&entry.key) != Some(&Value::Null) {
        return Ok(Err(format!(
            "evidence_unverified: row {} on origin/main is no router row with a bare Closes token for it",
            entry.decision
        )));
    }
    let cell = cell.decode_json()?;
    let decision = Decision {
        id: entry.decision.clone(),
        repo: repo.to_owned(),
        log: log.to_owned(),
        row,
    };
    Ok(Ok((decision, cell)))
}

/// Answer for the ops the caller sent, and add why an item is still in review.
fn report<'py>(
    py: &'py Python,
    reply: &Object<'py>,
    added: &BTreeSet<usize>,
    sent: usize,
    warnings: Vec<String>,
) -> Result<Object<'py>> {
    let mut value: Value = reply.decode_json()?;
    if added.is_empty() && warnings.is_empty() {
        return Ok(reply.owned());
    }
    if let Some(results) = value["results"].as_array_mut() {
        let mut index = 0;
        results.retain(|_| {
            index += 1;
            !added.contains(&(index - 1))
        });
    }
    value["applied"] = json!(sent);
    if !warnings.is_empty() {
        // A top-level list replaces the per-op warnings in the caller's report, so keep those.
        let mut all: Vec<Value> = value["results"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|row| row["warnings"].as_array().into_iter().flatten().cloned())
            .collect();
        all.extend(warnings.into_iter().map(Value::from));
        value["warnings"] = json!(all);
    }
    py.json(&value)
}
