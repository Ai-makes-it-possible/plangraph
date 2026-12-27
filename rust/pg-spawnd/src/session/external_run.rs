//! Fleet session registration and roster evidence for lifecycle recovery.

use super::{arguments::Arguments, process};
use crate::{
    external_run::Registered,
    lane_claim::{Call, Claims, Held},
};
use pg_worker_core::{turn_budget::safe_name, writer_start::writer_role};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const ADMITTED_FIELDS: [&str; 5] = [
    "item_keys",
    "lane_override",
    "admitted_base",
    "brief_path",
    "cwd",
];

/// Read the initial launch input in the target checkout and pin its typed base.
pub(super) fn fresh_prompt(prompt: &Path, cwd: &Path) -> io::Result<(String, Value)> {
    fresh_prompt_with(prompt, cwd, check_writer_lanes)
}

/// Validate typed membership before handing out the writer brief.
pub(super) fn fresh_prompt_with(
    prompt: &Path,
    cwd: &Path,
    check: impl FnOnce(&Path, &[String], Option<&str>) -> io::Result<Option<String>>,
) -> io::Result<(String, Value)> {
    let text = super::paths::read_text(prompt)?;
    let cwd = cwd.canonicalize()?;
    let (brief, batch) =
        crate::batch_writer_brief::render_input(&text, &cwd).map_err(io::Error::other)?;
    let Some(batch) = batch else {
        return Ok((text, json!({})));
    };
    let base = pin_base(&cwd, &batch.base)?;
    let keys = crate::lane_guard::canonical_keys(&batch.item_keys);
    let applied = check(&cwd, &keys, batch.lane_override.as_deref())?;
    // `lane_override` is the reason a refusal was passed with; the requested one stays beside it
    // for the recheck and never reaches the run record.
    let admitted = json!({
        "item_keys":keys, "lane_override":applied, "lane_override_reason":batch.lane_override,
        "admitted_base":base,
        "brief_path":prompt.canonicalize()?, "cwd":cwd,
    });
    Ok((super::compose_batch(&brief), admitted))
}

/// Use the same host roster and Keeper checks as the native writer adapter.
fn check_writer_lanes(
    cwd: &Path,
    keys: &[String],
    reason: Option<&str>,
) -> io::Result<Option<String>> {
    let state = spawner_state()?;
    crate::lane_launch::check_writer_lanes(
        &state,
        Some(cwd),
        None,
        keys,
        reason,
        |keys, repo, reason| crate::lane_keeper::admit(keys, repo, reason, &Default::default()),
    )
    .map_err(|error| io::Error::other(error.message))
}

/// Resolve only commits actually available to git in the launch checkout.
pub(super) fn pin_base(cwd: &Path, base: &str) -> io::Result<String> {
    crate::head_gate::git(
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )
    .map_err(|error| io::Error::other(format!("lane_base: {base:?}: {error}")))
}

/// Resolve the host's spawner state independently of its fleet launch directory.
pub(super) fn spawner_state() -> io::Result<PathBuf> {
    crate::state::resolve_state(None, |key| std::env::var_os(key)).map_err(io::Error::other)
}

/// Recover a respawn's gate inputs from the authoritative spawner run record.
pub(super) fn restart_admitted(state: &Path, spec: &Value) -> io::Result<Value> {
    let Some(id) = spec.get("run_id") else {
        if spec["batch_admitted"] == true || spec.get("admitted_base").is_some() {
            return Err(io::Error::other("admitted fleet launch has no run_id"));
        }
        return Ok(json!({}));
    };
    let id = id
        .as_str()
        .filter(|id| pg_worker_core::run::record::valid_run_id(id))
        .ok_or_else(|| io::Error::other("invalid original fleet run_id"))?;
    let original = crate::record_file::read_json(&state.join("runs").join(id).join("record.json"))
        .map_err(|error| io::Error::other(format!("could not read original {id}: {error:?}")))?;
    if original["run_id"] != id || original["run_kind"] != "fleet-session" {
        return Err(io::Error::other(
            "original record does not identify the fleet run",
        ));
    }
    if original.get("admitted_base").is_none() {
        if spec["batch_admitted"] == true {
            return Err(io::Error::other(
                "original fleet run has no batch admission",
            ));
        }
        return Ok(json!({}));
    }
    let mut admitted = serde_json::Map::new();
    for key in ADMITTED_FIELDS {
        let value = original
            .get(key)
            .ok_or_else(|| io::Error::other(format!("original fleet run is missing {key}")))?;
        admitted.insert(key.into(), value.clone());
    }
    if let Some(epochs) = original.get("keeper_owned_epochs") {
        let owner = original
            .get("keeper_claim_run_id")
            .unwrap_or(&original["run_id"]);
        if !owner
            .as_str()
            .is_some_and(pg_worker_core::run::record::valid_run_id)
        {
            return Err(io::Error::other(
                "invalid Keeper claim owner in original fleet record",
            ));
        }
        admitted.insert("keeper_owned_epochs".into(), epochs.clone());
        admitted.insert("keeper_claim_run_id".into(), owner.clone());
    }
    Ok(Value::Object(admitted))
}

/// Confirm inherited epochs through Keeper before starting a replacement writer.
pub(super) fn confirm_respawn_claims(admitted: &Value) -> io::Result<()> {
    if let Some(epochs) = admitted.get("keeper_owned_epochs") {
        let epochs: BTreeMap<String, u64> =
            serde_json::from_value(epochs.clone()).map_err(|_| {
                io::Error::other("invalid Keeper claim epochs in original fleet record")
            })?;
        if !epochs.is_empty() {
            let owner = admitted["keeper_claim_run_id"].as_str().ok_or_else(|| {
                io::Error::other("missing Keeper claim owner in original fleet record")
            })?;
            crate::lane_keeper::renew_existing(owner, &epochs).map_err(io::Error::other)?;
        }
    }
    Ok(())
}

/// Claim the keys of the checked launch before it starts; dropping the claims releases them.
pub(super) fn claim(keeper: Option<Call>, admitted: &mut Value) -> io::Result<Claims> {
    let Some(keeper) = keeper else {
        return Ok(Claims::default());
    };
    let keys: Vec<_> = admitted["item_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let reason = admitted["lane_override_reason"].as_str().map(str::to_owned);
    let (claims, overridden) =
        crate::lane_claim::take(keeper, &keys, &Held::default(), reason.is_some())
            .map_err(|refusal| io::Error::other(refusal.message))?;
    if overridden {
        admitted["lane_override"] = json!(reason);
    }
    Ok(claims)
}

/// Immediately before launch registration: check the lanes again, then claim.
pub(super) fn recheck(cwd: &Path, admitted: &mut Value, run_id: &str) -> io::Result<Claims> {
    recheck_with(cwd, admitted, check_writer_lanes)?;
    let claims = claim(crate::lane_keeper::login(run_id), admitted)?;
    if !claims.epochs().is_empty() {
        admitted["keeper_owned_epochs"] = json!(claims.epochs());
    }
    Ok(claims)
}

/// Recheck the keys recorded in the prepared fleet launch with the supplied lane source. The
/// answer of this last check is the override the record keeps.
pub(super) fn recheck_with(
    cwd: &Path,
    admitted: &mut Value,
    check: impl FnOnce(&Path, &[String], Option<&str>) -> io::Result<Option<String>>,
) -> io::Result<()> {
    let Some(keys) = admitted["item_keys"].as_array() else {
        return Ok(());
    };
    let keys: Vec<_> = keys
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let applied = check(cwd, &keys, admitted["lane_override_reason"].as_str())?;
    admitted["lane_override"] = json!(applied);
    Ok(())
}

/// Register the fleet child and retain the verified admission data from its launch.
pub(super) fn register(
    state: PathBuf,
    args: &Arguments,
    card: &Value,
    name: &str,
    host: &str,
    admitted: &Value,
    run_id: &str,
) -> io::Result<Registered> {
    let (role, item_key) = if admitted["admitted_base"].is_string() {
        ("implement", &admitted["item_keys"][0])
    } else {
        let suffix = args.role.rsplit('-').next().unwrap_or_default();
        let role = writer_role(suffix).unwrap_or(match suffix {
            "review" | "judge" | "research" => suffix,
            _ => "orchestrate",
        });
        (role, card)
    };
    let mut record = json!({
        "run_kind":"fleet-session", "fleet_session_name":name, "host":host, "role":role,
        "harness":"claude", "requested_model":args.model, "effort":args.effort,
        "item_key":item_key,
    });
    for key in ADMITTED_FIELDS
        .into_iter()
        .chain(["keeper_owned_epochs", "keeper_claim_run_id"])
    {
        if let Some(value) = admitted.get(key) {
            record[key] = value.clone();
        }
    }
    // The session that launched this one: completion events reach it by name. The
    // pattern is the Python twin `annotate_native` in spawner/notify.py.
    if let Some(parent) = args.option("parent").filter(|p| safe_name(p)) {
        record["parent_session"] = json!(parent);
    }
    Registered::start_with_id(state, record, run_id)
}

pub(crate) fn agent_roster() -> io::Result<Vec<Value>> {
    let output = process::capture(
        Command::new("claude").args(["agents", "--json", "--all"]),
        None,
        Duration::from_secs(5),
    )?;
    if !output.status.success() {
        return Err(io::Error::other("fleet agent roster failed"));
    }
    serde_json::from_slice(&output.stdout).map_err(io::Error::other)
}
