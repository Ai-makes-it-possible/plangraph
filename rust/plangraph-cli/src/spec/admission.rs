//! Pick the members of a writer batch that may start, after at most one spec refresh.

use super::refresh::ROUTE;
use crate::feeder::{SlowKeeper, Transport};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

/// A batch with waiting members starts its ready ones from this size on.
pub const BATCH_FLOOR: usize = 5;

/// What one launch attempt starts and what goes back to the ready pool.
#[derive(Debug, Default, PartialEq)]
pub struct Selection {
    pub start: Vec<String>,
    /// Keys returned to the pool, each with its finding.
    pub returned: Vec<(String, String)>,
    pub refreshed: bool,
    /// Started keys whose repaired packet the writer carries, each with the refreshed tip.
    pub repairs: Vec<(String, String)>,
}

/// Each enforced key's blocking finding, and the keys admitted on a refresh receipt.
#[derive(Default)]
struct Findings {
    blocked: Vec<(String, String)>,
    receipted: Vec<(String, String)>,
}

/// Ask the gate about `keys`. `None` means the Keeper announces no gate.
fn findings(keeper: &dyn Transport, keys: &[String]) -> Result<Option<Findings>, String> {
    let answer = match keeper.call(ROUTE, Some(json!({"op":"check","keys":keys}))) {
        Ok(answer) => answer,
        // A reachable Keeper from before the gate has no such route.
        Err(error) if error.contains("status=404") => return Ok(None),
        Err(error) => return Err(error),
    };
    let rows = answer["items"]
        .as_array()
        .ok_or("Keeper returned a malformed spec check")?;
    let mut found = Findings::default();
    for key in keys {
        let row = rows
            .iter()
            .find(|row| row["key"] == *key)
            .ok_or("Keeper left a key out of the spec check")?;
        let detail = row["detail"].as_str().unwrap_or_default();
        let Some(code) = row["code"].as_str() else {
            if let Some(tip) = detail.strip_prefix("receipt ") {
                found.receipted.push((key.clone(), tip.into()));
            }
            continue;
        };
        let finding = format!("{code}: {detail}");
        match row["mode"].as_str() {
            Some("notice") => eprintln!("spec notice: {key}: {finding}"),
            _ => found.blocked.push((key.clone(), finding)),
        }
    }
    Ok(Some(found))
}

/// Start all admitted keys. With waiting members, start the admitted ones only from
/// [`BATCH_FLOOR`] on or when the owner named the item; otherwise return every key.
pub fn select(
    keeper: &dyn Transport,
    keys: &[String],
    owner_named: bool,
    refresh: &mut dyn FnMut(&[String]) -> Result<Value, String>,
) -> Result<Selection, String> {
    let all = || Selection {
        start: keys.to_vec(),
        ..Selection::default()
    };
    if keys.is_empty() {
        return Ok(all());
    }
    let first = match findings(keeper, keys) {
        Ok(first) => first,
        Err(error) => {
            if keys
                .iter()
                .any(|key| pg_worker_core::spec_gate::enforced_by_default(key))
            {
                return Err(format!("spec_gate_unavailable: {error}"));
            }
            eprintln!("spec notice: gate unreadable: {error}");
            None
        }
    };
    let Some(mut found) = first else {
        return Ok(all());
    };
    let refreshed = !found.blocked.is_empty();
    if refreshed {
        let due: Vec<String> = found.blocked.iter().map(|(key, _)| key.clone()).collect();
        if let Err(error) = refresh(&due) {
            eprintln!("spec refresh: {error}");
        }
        found = findings(keeper, keys)?.ok_or("Keeper dropped the spec gate during a launch")?;
    }
    let waiting = found.blocked;
    let ready: Vec<String> = keys
        .iter()
        .filter(|key| waiting.iter().all(|(held, _)| held != *key))
        .cloned()
        .collect();
    let starts =
        waiting.is_empty() || ready.len() >= BATCH_FLOOR || (owner_named && !ready.is_empty());
    let mut selection = Selection {
        start: ready,
        returned: waiting,
        refreshed,
        repairs: found.receipted,
    };
    if !starts {
        selection.repairs.clear();
        let held = std::mem::take(&mut selection.start);
        selection.returned.extend(
            held.into_iter()
                .map(|key| (key, "below_batch_floor".into())),
        );
    }
    Ok(selection)
}

/// The same selection for a launch from this checkout: the refresh reads `origin/main` of `repo`.
/// Without a Keeper the spawner's own lane admission decides.
pub fn select_for_launch(
    env: &BTreeMap<String, String>,
    repo: &Path,
    keys: &[String],
    owner_named: bool,
) -> Result<Selection, String> {
    if !env.contains_key("PG_URL") {
        return Ok(Selection {
            start: keys.to_vec(),
            ..Selection::default()
        });
    }
    let keeper = SlowKeeper {
        env,
        max_time_secs: 30,
    };
    select(&keeper, keys, owner_named, &mut |due| {
        super::refresh::refresh(&keeper, repo, "origin/main", due, None)
    })
}

const TYPED_INPUT: &str = "PLANGRAPH-BATCH-INPUT-V1\n";

/// Tell the writer to carry each receipted repair in its pull request.
pub fn with_repairs(prompt: &str, repairs: &[(String, String)]) -> String {
    let line = |key: &str, tip: &str| {
        format!(
            "The spec packet of {key} was refreshed under a Keeper receipt: run `plangraph spec \
             repair --ref {tip} {key}` in your worktree and include the repaired files in your \
             pull request."
        )
    };
    let typed = prompt
        .strip_prefix(TYPED_INPUT)
        .and_then(|body| serde_json::from_str::<Value>(body).ok());
    if let Some(mut input) = typed {
        for item in input["items"].as_array_mut().into_iter().flatten() {
            if let Some((key, tip)) = repairs.iter().find(|(key, _)| item["key"] == **key) {
                let brief = item["brief"].as_str().unwrap_or_default();
                item["brief"] = json!(format!("{brief}\n{}", line(key, tip)));
            }
        }
        return format!("{TYPED_INPUT}{input}");
    }
    repairs
        .iter()
        .fold(prompt.to_owned(), |prompt, (key, tip)| {
            format!("{}\n\n{}\n", prompt.trim_end(), line(key, tip))
        })
}

/// The keys a hand launch names in its card, its typed batch input or its `Plan item:` lines.
fn launch_keys(card: &Value, prompt: &str, typed: Option<&Value>) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    let card_keys = [&card["item_key"], &card["item"]]
        .into_iter()
        .chain(card["item_keys"].as_array().into_iter().flatten());
    let typed_keys = typed
        .and_then(|input| input["items"].as_array())
        .into_iter()
        .flatten()
        .map(|item| &item["key"]);
    let lines = prompt
        .lines()
        .filter_map(|line| line.strip_prefix("Plan item: "))
        .filter_map(|rest| rest.split_whitespace().next());
    for key in card_keys
        .chain(typed_keys)
        .filter_map(Value::as_str)
        .chain(lines)
    {
        if key.contains(':') && !keys.iter().any(|known| known == key) {
            keys.push(key.into());
        }
    }
    keys
}

/// The card and brief of a hand launch that lost waiting members; `None` keeps the original.
#[derive(Debug, Default)]
pub struct Narrowed {
    pub card: Option<Value>,
    pub prompt: Option<String>,
}

/// Apply the ready-subset rule to a hand launch and report both subsets.
pub fn admit_launch(
    env: &BTreeMap<String, String>,
    card: &Value,
    prompt: &str,
) -> Result<Narrowed, String> {
    let typed: Option<Value> = prompt
        .strip_prefix(TYPED_INPUT)
        .and_then(|body| serde_json::from_str(body).ok());
    let keys = launch_keys(card, prompt, typed.as_ref());
    let repo = Path::new(card["repo"].as_str().unwrap_or("."));
    let selection = select_for_launch(env, repo, &keys, card["owner_named"] == true)?;
    if selection.refreshed {
        eprintln!("spec refresh: ran for this launch");
    }
    let carry = |narrowed: Option<String>| match selection.repairs.as_slice() {
        [] => narrowed,
        repairs => Some(with_repairs(narrowed.as_deref().unwrap_or(prompt), repairs)),
    };
    if selection.returned.is_empty() {
        return Ok(Narrowed {
            card: None,
            prompt: carry(None),
        });
    }
    for (key, reason) in &selection.returned {
        eprintln!("returned to the pool: {key}: {reason}");
    }
    if selection.start.is_empty() {
        return Err("spec gate: no member of this launch starts".into());
    }
    eprintln!("started: {}", selection.start.join(", "));
    let held = |key: &Value| {
        key.as_str()
            .is_some_and(|key| selection.returned.iter().any(|(held, _)| held == key))
    };
    let mut narrowed = Narrowed::default();
    if card["item_keys"].is_array() || held(&card["item_key"]) {
        let mut card = card.clone();
        card["item_keys"] = json!(selection.start);
        card["item_key"] = json!(selection.start[0]);
        // The spawner accepts a short roster only with this reason, which it verifies.
        if (2..BATCH_FLOOR).contains(&selection.start.len()) && card["batch_reason"].is_null() {
            card["batch_reason"] = json!("no-related-ready-item");
        }
        narrowed.card = Some(card);
    }
    if let Some(mut input) = typed {
        if let Some(items) = input["items"].as_array_mut() {
            items.retain(|item| !held(&item["key"]));
        }
        if let Some(trailers) = input["run"]["trailers"].as_array_mut() {
            trailers.retain(|line| {
                !selection
                    .returned
                    .iter()
                    .any(|(key, _)| line.as_str() == Some(format!("Plan-Item: {key}").as_str()))
            });
        }
        narrowed.prompt = Some(format!("{TYPED_INPUT}{input}"));
    } else if selection
        .returned
        .iter()
        .any(|(key, _)| prompt.contains(key))
    {
        return Err("spec gate: remove the returned keys from the brief and launch again".into());
    }
    narrowed.prompt = carry(narrowed.prompt);
    Ok(narrowed)
}
