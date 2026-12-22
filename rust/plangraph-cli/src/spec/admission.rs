//! Pick the members of a writer batch that may start, after at most one spec refresh.

use super::refresh::ROUTE;
use crate::feeder::{SlowKeeper, Transport};
use pg_worker_core::{
    brief_keys::{batch_payload, card_keys, statement_keys, BATCH_PREFIX},
    run::record::normalize_item_key,
};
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

/// Tell the writer to carry each receipted repair in its pull request.
pub fn with_repairs(prompt: &str, repairs: &[(String, String)]) -> String {
    let line = |key: &str, tip: &str| {
        format!(
            "The spec packet of {key} was refreshed under a Keeper receipt: run `plangraph spec \
             repair --ref {tip} {key}` in your worktree and include the repaired files in your \
             pull request."
        )
    };
    let typed = batch_payload(prompt).and_then(|body| serde_json::from_str::<Value>(body).ok());
    if let Some(mut input) = typed {
        for item in members(&mut input, "items") {
            if let Some((key, tip)) = repairs.iter().find(|(key, _)| item["key"] == **key) {
                let brief = item["brief"].as_str().unwrap_or_default();
                item["brief"] = json!(format!("{brief}\n{}", line(key, tip)));
            }
        }
        return format!("{BATCH_PREFIX}{input}");
    }
    repairs
        .iter()
        .fold(prompt.to_owned(), |prompt, (key, tip)| {
            format!("{}\n\n{}\n", prompt.trim_end(), line(key, tip))
        })
}

/// The entries of one array of a caller's batch input; a malformed input has none.
fn members<'a>(input: &'a mut Value, name: &str) -> impl Iterator<Item = &'a mut Value> {
    input
        .get_mut(name)
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
}

/// The keys a hand launch assigns, as the spawner reads them: the typed batch members, else the
/// statement lines of the brief, then the keys of the card.
fn launch_keys(env: &BTreeMap<String, String>, card: &Value, prompt: &str) -> Vec<String> {
    let typed = batch_payload(prompt).and_then(|body| serde_json::from_str::<Value>(body).ok());
    let brief = match &typed {
        Some(input) => input["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item["key"].as_str().map(str::to_owned))
            .collect(),
        None => statement_keys(prompt),
    };
    let named = card_keys(card, env.get("PLANGRAPH_SPAWN_ITEM").cloned());
    let mut keys: Vec<String> = Vec::new();
    for key in brief.iter().chain(&named) {
        let key = normalize_item_key(key);
        if pg_worker_core::run::record::valid_item_key(&key) && !keys.contains(&key) {
            keys.push(key);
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
    // The spawner reads a brief without its byte order mark.
    let prompt = prompt.strip_prefix('\u{feff}').unwrap_or(prompt);
    let keys = launch_keys(env, card, prompt);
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
    let returned = |key: &str| {
        let key = normalize_item_key(key);
        selection.returned.iter().any(|(held, _)| *held == key)
    };
    let held = |key: &Value| key.as_str().is_some_and(returned);
    let mut narrowed = Narrowed::default();
    if card["item_keys"].is_array() || held(&card["item_key"]) || held(&card["item"]) {
        let mut card = card.clone();
        if let Some(fields) = card.as_object_mut() {
            fields.remove("item");
            fields.insert("item_key".into(), json!(selection.start[0]));
            if selection.start.len() > 1 {
                fields.insert("item_keys".into(), json!(selection.start));
            } else {
                // One item is an ordinary launch: no roster and no batch reason.
                fields.remove("item_keys");
                fields.remove("batch_reason");
            }
        }
        narrowed.card = Some(card);
    }
    let typed = batch_payload(prompt).and_then(|body| serde_json::from_str::<Value>(body).ok());
    if let Some(mut input) = typed {
        if let Some(items) = input.get_mut("items").and_then(Value::as_array_mut) {
            items.retain(|item| !held(&item["key"]));
        }
        if let Some(trailers) = input
            .get_mut("run")
            .and_then(|run| run.get_mut("trailers"))
            .and_then(Value::as_array_mut)
        {
            trailers.retain(|line| {
                !line
                    .as_str()
                    .and_then(|line| line.strip_prefix("Plan-Item: "))
                    .is_some_and(returned)
            });
        }
        narrowed.prompt = Some(format!("{BATCH_PREFIX}{input}"));
    } else if statement_keys(prompt).iter().any(|key| returned(key)) {
        return Err("spec gate: remove the returned keys from the brief and launch again".into());
    }
    narrowed.prompt = carry(narrowed.prompt);
    Ok(narrowed)
}
