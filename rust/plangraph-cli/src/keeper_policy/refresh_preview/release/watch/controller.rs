//! Select merged receipts on the controller's existing close tick.
use super::*;
use crate::{
    ci_watch::github::repository,
    deploy_manifest::roles::registry_host_roles,
    keeper_policy::refresh_preview::{Result, Session},
    land::{
        deploy::{derive_landed, plan_with_roles, NoProbe},
        git,
    },
};
use pg_worker_core::{
    hosts::HostRegistry,
    run::{chain_record::Step, record::valid_run_id},
};
use serde_json::{json, Value};
use std::fs;

const PROJECT: &str = "plangraph";

/// Reuse this pass's release snapshot while the existing apply lock owns publication.
pub(in crate::keeper_policy::refresh_preview) fn tick(session: &Session<'_>) {
    if let Err(reason) = advance(session) {
        eprintln!(
            "{}",
            json!({"event":"install_watch_pending","reason":reason})
        );
    }
}

/// Poll only on the configured controller, using the same repository the close scanned.
fn advance(session: &Session<'_>) -> Result<()> {
    let Some(registry) = std::env::var_os("PG_LANDING_HOSTS").filter(|value| !value.is_empty())
    else {
        return Ok(());
    };
    let registry =
        HostRegistry::load(Path::new(&registry)).map_err(|_| "landing registry unavailable")?;
    let controller = registry.self_host();
    if !controller.orchestration_only
        || registry
            .hosts
            .iter()
            .filter(|host| host.orchestration_only)
            .count()
            != 1
    {
        return Ok(());
    }
    let state = Path::new(&controller.state_dir);
    let runs = match fs::read_dir(state.join("runs")) {
        Ok(runs) => runs,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err("controller run directory unavailable".into()),
    };
    let merged = runs
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let run = entry.file_name().into_string().ok()?;
            if !valid_run_id(&run) || !entry.file_type().ok()?.is_dir() {
                return None;
            }
            let row = chain_record::owned(state, &run, true).remove(LandingQueue::FILE)?;
            serde_json::from_value::<Receipt<LandingQueue>>(row)
                .ok()
                .filter(|row| row.common.state == "merged")
        })
        .collect::<Vec<_>>();
    if merged.is_empty() {
        return Ok(());
    }
    let py = session.py;
    let project = py.text(PROJECT)?;
    let bundle = session.refresh.attr("_bundle")?;
    let get = |key| bundle.method("__getitem__", &[&py.text(key)?]);
    let index = get("_warmed")?.method("get", &[&project])?;
    if !index.truth()? {
        return Err("current merged history unavailable".into());
    }
    let history = index.method("__getitem__", &[&py.text("merged_history")?])?;
    let store = session.server.attr("store")?;
    let repo: String = store
        .method("_adapter", &[&py.text("git")?])?
        .method("repo_path", &[&project])?
        .decode_json()?;
    let repo = Path::new(&repo);
    let slug = py.native(|| repository(&git::out(repo, &["remote", "get-url", "origin"])?))?;
    let releases: Coverage = get("_release_coverage")?.decode_json()?;
    let now = Utc::now();
    for queued in merged
        .iter()
        .filter(|row| row.common.repository.eq_ignore_ascii_case(&slug))
    {
        let pin = queued
            .detail
            .landing
            .merge_commit
            .as_deref()
            .ok_or("missing selected merge")?;
        let selected: Option<(Vec<String>, Value)> =
            history.method("get", &[&py.text(pin)?])?.decode_json()?;
        let result = (|| {
            let base = selected
                .as_ref()
                .filter(|(_, row)| !row.is_null())
                .and_then(|(parents, _)| parents.first())
                .ok_or("selected merge unavailable in current history")?;
            let declared = declared_hosts(session, queued, &registry)?;
            py.native(|| {
                let goals = goals(repo, base, pin, &registry, &declared)?;
                observe(state, queued, &goals, &releases, now)
            })
        })();
        eprintln!(
            "{}",
            match result {
                Ok(receipt) =>
                    json!({"event":"install_watch","run":queued.common.writer_run_id,"merge":pin,
                "state":receipt.common.state,"reason":receipt.common.reason}),
                Err(reason) =>
                    json!({"event":"install_watch_pending","run":queued.common.writer_run_id,"merge":pin,
                "reason":reason}),
            }
        );
    }
    Ok(())
}

/// Read deployment declarations only for the merged receipt's item roster.
fn declared_hosts(
    session: &Session<'_>,
    queued: &Receipt<LandingQueue>,
    registry: &HostRegistry,
) -> Result<BTreeMap<String, Vec<String>>> {
    let py = session.py;
    let evidence = py.module("plangraph.keeper.evidence")?;
    let reader = session.server.method("read_store", &[])?;
    py.with(&reader, |store| {
        queued
            .common
            .items
            .iter()
            .map(|item| {
                let row = store.method("_item", &[&py.text(&item.key)?])?;
                if !row.truth()? {
                    return Err("merged item's deployment scope unavailable".into());
                }
                let names: Vec<String> = evidence.method("deploy_hosts", &[&row])?.decode_json()?;
                Ok((
                    item.key.clone(),
                    names.iter().map(|name| host_id(registry, name)).collect(),
                ))
            })
            .collect()
    })
}

/// Keep unresolved host names so the deployment planner reports them as blockers.
fn host_id(registry: &HostRegistry, name: &str) -> String {
    registry
        .resolve(name)
        .map_or(name, |host| host.id.as_str())
        .to_owned()
}

/// Derive required host answers from the same landed range and role rules as deployment planning.
fn goals(
    repo: &Path,
    base: &str,
    pin: &str,
    registry: &HostRegistry,
    declared: &BTreeMap<String, Vec<String>>,
) -> Result<Goals> {
    let mut parts = derive_landed(repo, base, pin)?;
    for part in &mut parts {
        part.trailer_hosts = part
            .trailer_hosts
            .iter()
            .map(|host| host_id(registry, host))
            .collect();
    }
    let roles = registry
        .hosts
        .iter()
        .filter(|host| host.repos.contains_key(PROJECT))
        .map(|host| Ok((host.id.clone(), registry_host_roles(host)?)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let authorized = roles.keys().cloned().collect();
    let plan = plan_with_roles(&parts, declared, &authorized, &roles, &NoProbe);
    if !plan.blockers.is_empty() {
        return Err("required host scope unresolved".into());
    }
    let mut goals = Goals::new();
    for target in plan.targets {
        goals.entry(target.host).or_default().insert(target.family);
    }
    Ok(goals)
}
