//! Attach deployment classification to Keeper's existing close and read transactions.
use super::{
    batch::{invoke, keywords, method},
    delivery::refused,
    named_close::POLICY,
    scheduled_close::{self, Rules},
    Object, Python, Raw, Result,
};
use crate::keeper_policy::refresh_preview::deployment::{Classification, HostScope};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};
mod read;
mod readiness;
mod record;
mod retry;
mod undeployed;

pub(super) use readiness::{ready_requirements, CompletionCounts, DEPLOYED};

// Match keeper_current_deployment for one current done item using the
// (key, epoch, close_seq) primary key in descending close order.
pub(super) const LATEST_FOR_ITEM: &str = "SELECT * FROM keeper_deployment
    WHERE key=i.key AND epoch=i.epoch ORDER BY close_seq DESC LIMIT 1";

static AUTO: super::MethodDef = method(c"native_named_merge_only", named_auto_close);
static SCAN: super::MethodDef = method(c"native_named_delivery_pin", delivery_pin);
static LAND: super::MethodDef = keywords(c"native_named_merge_landed", record::named);
static ORDINARY_LAND: super::MethodDef =
    keywords(c"native_ordinary_merge_landed", record::ordinary);
static SHOW: super::MethodDef = method(c"native_deployment_show", read::show);
static READY_DATA: super::MethodDef = keywords(c"native_deployment_ready_data", read::ready_data);
static SNAPSHOT: super::MethodDef = keywords(c"native_deployment_snapshot", read::snapshot);

impl Python {
    pub(in super::super) fn deployment_client(&self, args: &[String]) -> Result<i32> {
        read::install_text(self)?;
        super::project_access::install_text(self)?;
        super::claim_activity::install_text(self)?;
        super::deployment_graph::install_client(self, args)?;
        let cli = self.module("plangraph.keeper.cli")?;
        match cli
            .attr("main")?
            .call_preserving_error(&[&self.json(&args)?], || Ok(()))?
        {
            Some(status) => Ok(status.decode_json::<Option<i32>>()?.unwrap_or(0)),
            None => {
                // CPython's command-line handler preserves argparse's SystemExit status.
                unsafe { (self.0.print_exception)(0) };
                Ok(1)
            }
        }
    }

    /// Install native descriptors before Keeper serves its first request.
    pub(in super::super) fn bind_deployment(&self) -> Result<()> {
        let waiver = self
            .module("plangraph.keeper.store_waiver")?
            .attr("WaiverMixin")?;
        let read = self
            .module("plangraph.keeper.store_read")?
            .attr("ReadMixin")?;
        self.bind_method(&waiver, "_auto_close_one", &AUTO)?;
        self.bind_method(&waiver, "_land_merged", &ORDINARY_LAND)?;
        self.bind_method(&read, "_show", &SHOW)?;
        self.bind_method(&read, "_brief", &SHOW)?;
        self.bind_method(&read, "_snapshot", &SNAPSHOT)?;
        self.bind_method(&read, "ready_data", &READY_DATA)?;
        read::name_fields(self)?;
        read::install_text(self)?;
        super::deployment_graph::install(self)?;
        undeployed::install(self)?;
        super::unread_body::install(self)
    }

    /// Preserve inherited method binding without evaluating Python source.
    pub(super) fn bind_method(
        &self,
        class: &Object<'_>,
        name: &str,
        callback: &'static super::MethodDef,
    ) -> Result<()> {
        let original = class.attr(name)?;
        let native = self.scoped_callable(callback, &original)?;
        let functools = self.module("functools")?;
        let callable = functools.method("partial", &[&native])?;
        // The spec hooks bind named Store arguments using the original signature.
        callable.set("__wrapped__", &original)?;
        let descriptor = functools.method("partialmethod", &[&callable])?;
        class.set(name, &descriptor)
    }
}

/// Execute parameterized SQL through the transaction's own adapter.
pub(super) fn query<'py>(
    py: &'py Python,
    store: &Object<'py>,
    sql: &str,
    params: &[&Object<'py>],
) -> Result<Object<'py>> {
    store
        .attr("conn")?
        .method("execute", &[&py.text(sql)?, &py.arguments(params)?])
}

/// Decode a set-based SQL projection encoded as JSON by PostgreSQL.
pub(super) fn select<'py, T: DeserializeOwned>(
    py: &'py Python,
    store: &Object<'py>,
    sql: &str,
    params: &[&Object<'py>],
) -> Result<T> {
    let rows = query(py, store, sql, params)?;
    let row = rows.method("fetchone", &[])?;
    let encoded = row.method("__getitem__", &[&py.int(0)?])?;
    serde_json::from_str(&py.decode(&encoded)?)
        .map_err(|error| format!("invalid deployment projection: {error}"))
}

const INSTALLED: &str = "SELECT (to_regclass('keeper_current_deployment') IS NOT NULL)::text";

/// Permit an additive rollout while the binary and native schema are installed separately.
pub(in super::super) fn installed(py: &Python, store: &Object<'_>) -> Result<bool> {
    select(py, store, INSTALLED, &[])
}

/// Select the revision source available in this reader's schema.
pub(super) enum Revision {
    Tracked(String),
    Legacy,
    Absent,
}

/// Find the revision without scanning the deployment tables.
pub(super) fn revision<E>(
    mut value: impl FnMut(&str) -> std::result::Result<String, E>,
) -> std::result::Result<Revision, E> {
    match value(
        "SELECT CASE WHEN to_regclass('keeper_snapshot_read_revision') IS NOT NULL THEN 'revision'
        WHEN to_regclass('keeper_current_deployment') IS NOT NULL THEN 'legacy' ELSE 'absent' END",
    )?
    .as_str()
    {
        "revision" => value(
            "SELECT 'read:' || revision::text FROM keeper_snapshot_read_revision WHERE singleton",
        )
        .map(Revision::Tracked),
        "legacy" => Ok(Revision::Legacy),
        _ => Ok(Revision::Absent),
    }
}

/// Version pre-32 snapshots using the committed row identities of both deployment tables.
pub(super) fn legacy_mark<E>(
    mut value: impl FnMut(&str) -> std::result::Result<String, E>,
) -> std::result::Result<String, E> {
    // The audit table misses the edge triggers and direct updates.
    value(
        "SELECT concat_ws(':',
            (SELECT concat_ws(',', count(*), sum(hashtextextended(concat(ctid, xmin), 0)))
             FROM keeper_deployment),
            (SELECT concat_ws(',', count(*), sum(hashtextextended(concat(ctid, xmin), 0)))
             FROM keeper_deployed_edges))",
    )
}

/// Summarize the effective states of the rows a snapshot returns.
pub(super) fn put_counts(
    py: &Python,
    snapshot: &Object<'_>,
    states: &BTreeMap<String, usize>,
) -> Result<()> {
    let done = states.get("done").copied().unwrap_or(0);
    let deployed = states.get("deployed").copied().unwrap_or(0);
    let counts = json!({
        "states": states, "done": done, "deployed": deployed, "completed": done + deployed
    });
    put(py, snapshot, "effective_counts", &py.json(&counts)?)
}

/// Read a Python mapping entry.
pub(super) fn get<'py>(py: &'py Python, row: &Object<'py>, key: &str) -> Result<Object<'py>> {
    row.method("__getitem__", &[&py.text(key)?])
}

/// Write an additive field without replacing the original response.
pub(super) fn put(py: &Python, row: &Object<'_>, key: &str, value: &Object<'_>) -> Result<()> {
    row.method("__setitem__", &[&py.text(key)?, value])
        .map(|_| ())
}

/// Apply the merge-only policy only to a private view: a named one's row, or a scheduled pass.
unsafe extern "C" fn named_auto_close(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let selected = store.attr_or_none(POLICY)?;
        let item = args.tuple_at(2)?;
        match scheduled_close::rules(py, &store, &selected, &item)? {
            Rules::Ordinary => return original.forward_preserving_error(&args, || Ok(())),
            Rules::Refuse(code, reason) => return refused(py, code, &reason),
            Rules::MergeOnly => {}
        }
        let fields = store.attr("__dict__")?;
        let none = py.module("builtins")?.attr("None")?;
        let classification = classify(py, &store, &item)
            .unwrap_or_else(|_| Classification::unknown("delivery_attribution_unavailable"));
        let project = store.method("_merge_project", &[&item])?;
        let warmed = store.attr("_warmed")?.method("get", &[&project])?;
        let pin = warmed.method("get", &[&py.text("target")?])?;
        let land = py.arguments(&[
            &store,
            &store.attr("_land_merged")?,
            &py.json(&classification)?,
        ])?;
        let replacements = [
            ("_auto_deploy_scan", py.scoped_callable(&SCAN, &store)?),
            ("_live_status", py.select_page(&none)?),
            ("_require_live_evidence", py.select_page(&none)?),
            ("_frozen_release_coverage", py.select_page(&py.dict()?)?),
            (
                "_deploy_pending",
                py.select_page(&py.json(&Vec::<String>::new())?)?,
            ),
            ("_land_merged", py.scoped_callable(&LAND, &land)?),
        ];
        let mut previous = Vec::new();
        for (name, replacement) in &replacements {
            let key = py.text(name)?;
            let original = fields.method("get", &[&key, &none])?;
            previous.push((key, original));
            store.set(name, replacement)?;
        }
        let result = original.forward_preserving_error(&args, || {
            for (name, value) in previous {
                if value.value == none.value {
                    fields.method("pop", &[&name, &none])?;
                } else {
                    fields.method("__setitem__", &[&name, &value])?;
                }
            }
            Ok(())
        })?;
        if let Some(row) = &result {
            let mut deployment =
                serde_json::to_value(&classification).map_err(|error| error.to_string())?;
            deployment["version"] = json!(1);
            if let Some(fields) = deployment.as_object_mut() {
                fields.remove("retry");
            }
            put(py, row, "deployment", &py.json(&deployment)?)?;
            put(py, row, "pinned_main", &pin)?;
            scheduled_close::closed(py, &selected, &item)?;
        }
        Ok(result)
    })
}

/// Keep the warmed landing pin even when the deployment diff or host lookup was unavailable.
unsafe extern "C" fn delivery_pin(store: Raw, args: Raw) -> Raw {
    invoke(store, args, |py, store, args| {
        let item = args.tuple_at(0)?;
        let project = store.method("_merge_project", &[&item])?;
        let key = get(py, &item, "key")?;
        let pair = py.arguments(&[&project, &key])?;
        let warmed = store.attr("_warmed")?.method("get", &[&project])?;
        if !warmed.truth()? {
            return refused(py, "evidence_unverified", "named_landing_not_warm");
        }
        let target = get(py, &warmed, "target")?;
        if !target.truth()? {
            return refused(py, "evidence_unverified", "named_landing_pin_unavailable");
        }
        // The tip stands in for a failed scan only when the item names no merge of its own.
        let explicit = store
            .method("_merge_repository", &[&item])?
            .tuple_at(1)?
            .truth()?;
        let mut verified = false;
        let hit = store.attr("_deploy_warm")?.method("get", &[&pair])?;
        let empty = py.json(&Vec::<String>::new())?;
        let no_hosts = py.dict()?;
        let mut token = py.arguments(&[&target, &empty, &no_hosts])?;
        let mut changes = empty;
        if hit.truth()? {
            let prior = get(py, &hit, "token")?;
            let same = prior.truth()?
                && prior
                    .method("__getitem__", &[&py.int(0)?])?
                    .method("__eq__", &[&target])?
                    .truth()?;
            if same
                && get(py, &hit, "text")?
                    .method("__eq__", &[&store.method("_merge_text", &[&item])?])?
                    .truth()?
            {
                let paths = get(py, &hit, "changes")?;
                if paths.truth()? {
                    token = get(py, &hit, "token")?;
                    changes = paths;
                    verified = true;
                }
            }
        }
        if explicit && !verified {
            return refused(py, "evidence_unverified", "merge_repo_revision_unverified");
        }
        if !store
            .method("_deploy_scan_current", &[&item, &token])?
            .truth()?
        {
            return refused(py, "conflict", "merged_on_default_changed");
        }
        Ok(Some(py.arguments(&[&token, &changes])?))
    })
}

/// Use the exact item-scoped path result captured by the existing warm scan.
fn classify(py: &Python, store: &Object<'_>, item: &Object<'_>) -> Result<Classification> {
    let project = store.method("_merge_project", &[item])?;
    let warm = store.attr("_deploy_warm")?;
    let lookup = py.arguments(&[&project, &get(py, item, "key")?])?;
    let hit = warm.method("get", &[&lookup])?;
    if !hit.truth()? {
        return Ok(Classification::unknown("delivery_paths_unavailable"));
    }
    let token = get(py, &hit, "token")?;
    if !token.truth()? {
        return Ok(Classification::unknown("delivery_paths_unavailable"));
    }
    let tip = py.decode(&token.method("__getitem__", &[&py.int(0)?])?)?;
    let changes = get(py, &hit, "changes")?;
    if !changes.truth()? {
        return Ok(Classification::unknown("delivery_paths_unavailable"));
    }
    let types = py.module("plangraph.keeper.evidence_types")?;
    let live = types.method("has_live_clause", &[item])?.truth()?;
    let paths = py.module("builtins")?.method("list", &[&changes])?;
    let paths: Vec<(String, String)> = paths.decode_json()?;
    let ordinary: Vec<_> = paths
        .iter()
        .filter(|(_, path)| !path.starts_with("research/"))
        .collect();
    let non_runtime = ordinary.is_empty()
        || types
            .method("no_runtime_change", &[&py.json(&ordinary)?])?
            .truth()?;
    let commits: Value = get(py, &hit, "commits")?.decode_json()?;
    if let Some(commits) = commits.as_array() {
        let warmed = store.attr("_warmed")?.method("get", &[&project])?;
        let trailers = warmed.method("get", &[&py.text("trailed")?])?;
        if trailers.truth()? {
            for commit in commits {
                let Some(sha) = commit["sha"].as_str() else {
                    continue;
                };
                let names = trailers.method("get", &[&py.text(sha)?])?;
                if names.truth()? && names.method("__len__", &[])?.decode_json::<usize>()? > 1 {
                    return Ok(Classification::unknown("shared_delivery_attribution"));
                }
            }
        }
    }
    let git = store.method("_adapter", &[&py.text("git")?])?;
    let repo = git.method("repo_path", &[&project])?;
    let repo = py.decode(&py.module("os")?.method("fspath", &[&repo])?)?;
    let project = py.decode(&project)?;
    let named = py
        .module("plangraph.keeper.evidence")?
        .method("deploy_hosts", &[item])?;
    let parts = token.method("__getitem__", &[&py.int(2)?])?;
    let encoded = py.module("json")?.attr("dumps")?.call(
        &[&parts],
        &[("default", &py.module("builtins")?.attr("list")?)],
    )?;
    let scope = HostScope {
        named: named.decode_json()?,
        parts: serde_json::from_str(&py.decode(&encoded)?)
            .map_err(|error| format!("invalid landing host declarations: {error}"))?,
    };
    let inputs = retry::Inputs {
        project,
        tip,
        paths,
        live,
        non_runtime,
        scope,
    };
    let mut classification = py.native(|| inputs.classify(Path::new(&repo)));
    if classification.is_unresolved() {
        classification.retry =
            Some(serde_json::to_value(&inputs).map_err(|error| error.to_string())?);
    }
    Ok(classification)
}

/// Read back the persisted explicit requirements for copy rehearsal.
pub(in super::super) fn requirement_overlay<'py>(
    py: &'py Python,
    store: &Object<'py>,
) -> Result<impl serde::Serialize> {
    super::deployment_graph::requirements(py, store, false, None)
}

/// Collect the stored deployment dispositions once for the authorized copy report.
pub(in super::super) fn rehearsal_projection<'py>(
    py: &'py Python,
    store: &Object<'py>,
) -> Result<Value> {
    if !installed(py, store)? {
        return Ok(json!({}));
    }
    select(
        py,
        store,
        "SELECT COALESCE(jsonb_object_agg(key, to_jsonb(d)), '{}'::jsonb)::text
        FROM keeper_current_deployment d",
        &[],
    )
}

#[cfg(test)]
mod tests;
