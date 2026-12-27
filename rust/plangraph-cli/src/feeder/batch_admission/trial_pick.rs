//! Verify the locally saved dispatch or the forwarded trial pick and its placed checkout.

use crate::feeder::{picks, sources::host_override, Env};
use pg_worker_core::{
    host_command,
    run::chain_record::{Pick, Receipt},
    workspace_resolver::{git_command, is_placement_branch},
};
use serde_json::Value;
use std::{path::Path, time::Duration};

/// Verify a named pick before applying the single-item size rule.
pub(super) fn admit(env: &Env, card: &Value) -> Result<bool, String> {
    read(env, card).map_err(|reason| format!("batch_size: {reason}"))
}

/// Require a dispatching pick on the sender and a consistent carried pick on the placed host.
fn read(env: &Env, card: &Value) -> Result<bool, String> {
    let Some(delivered) = Receipt::<Pick>::from_batch_card(card)? else {
        return Ok(false);
    };
    let home = env.get("HOME").ok_or("feeder home unavailable")?;
    let state = picks::state_path(Path::new(home));
    let key = &delivered.common.batch_id;
    if let Some(saved) = picks::Saved::read(&state, key)? {
        if saved.receipt.common.state != "dispatching" || delivered != saved.record_for_run(key) {
            return Err("launch card differs from the stored trial pick".into());
        }
        Receipt::<Pick>::resolve_batch_base(card, None)?;
    } else {
        let host = host_override(env)
            .filter(|host| env.get("PLANGRAPH_PLACED_HOST").map(String::as_str) == Some(*host))
            .ok_or("no stored trial pick")?;
        if picks::has_current_pick(&state)? {
            return Err("no stored trial pick for this dispatch".into());
        }
        check_forwarded_pick(host, card, &delivered)?;
    }
    Ok(true)
}

/// Require the forwarded dispatch identity and an exact local placement branch at its pinned commit.
fn check_forwarded_pick(host: &str, card: &Value, pick: &Receipt<Pick>) -> Result<(), String> {
    let sender = card["pick_sender_host"]
        .as_str()
        .filter(|sender| !sender.trim().is_empty())
        .ok_or("missing pick sender host")?;
    if sender == host {
        return Err("pick sender is this host and has no stored trial pick".into());
    }
    let key = &pick.common.batch_id;
    if pick.common.writer_run_id != *key {
        return Err("forwarded pick receipt differs from the dispatch ID".into());
    }
    pick.authorize(key).map_err(|error| error.to_string())?;
    let branch = card["base_ref"]
        .as_str()
        .filter(|branch| is_placement_branch(branch))
        .ok_or("missing pick placement branch")?;
    let checkout = card["repo"].as_str().ok_or("missing pick checkout")?;
    let listing = host_command::output(
        git_command(Path::new(checkout)).args([
            "for-each-ref",
            "--format=%(refname) %(objecttype) %(objectname)",
            "--",
            branch,
        ]),
        Duration::from_secs(5),
    )
    .map_err(|error| format!("cannot resolve pick placement branch: {error}"))?;
    let prefix = format!("{branch} commit ");
    let listing =
        std::str::from_utf8(&listing).map_err(|_| "cannot resolve pick placement branch")?;
    let commit = listing
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .ok_or("cannot resolve pick placement branch in the launch checkout")?;
    if card["batch_steps"]["base"] != commit {
        return Err("pick placement branch resolves to a different commit".into());
    }
    Ok(())
}
