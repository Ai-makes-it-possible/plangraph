//! Build and render the spec set for a Keeper key.

mod batch;
mod packet;
pub(crate) use packet::validate as validate_packet;
pub(crate) mod prerequisite_git;
mod prerequisite_report;
pub(crate) mod prerequisites;
mod render;
mod rows;
mod start;

use crate::feeder::{SlowKeeper, Transport};
use std::collections::BTreeMap;
use std::path::Path;

/// Dispatch spec generation, Keeper linking, or validation and brief rendering.
pub fn run(env: &BTreeMap<String, String>, args: &[String]) -> i32 {
    let result = match args {
        [verb, key, repo, plan, flags @ ..]
            if verb == "start" && (flags.is_empty() || flags == ["--link"]) =>
        {
            start::start(key, Path::new(repo), plan).and_then(|references| {
                if !flags.is_empty() {
                    link(
                        &SlowKeeper {
                            env,
                            max_time_secs: 30,
                        },
                        key,
                        &references,
                    )?;
                }
                Ok(references)
            })
        }
        [verb, key, options @ ..] if verb == "render" => render::render(key, options),
        [verb, key] if verb == "claim" => gate(env, serde_json::json!({"claim_for_spec": key})),
        [verb] if verb == "starts" => gate(env, serde_json::json!({"report_hours": 24})),
        [verb, flag, hours] if verb == "starts" && flag == "--hours" => hours
            .parse::<u64>()
            .map_err(|_| "--hours requires a whole number".to_owned())
            .and_then(|hours| gate(env, serde_json::json!({"report_hours": hours}))),
        [verb, check, keys @ ..] if verb == "batch" && check == "check" && !keys.is_empty() => {
            batch::check(keys)
        }
        [verb, flag, rev, file_flag, file]
            if verb == "prerequisites-report" && flag == "--rev" && file_flag == "--snapshot" =>
        {
            prerequisite_report::report(Path::new("."), rev, Path::new(file))
        }
        _ => Err(concat!(
            "usage: plangraph spec start PROJECT:KEY PLAN_REPO PLAN_PATH [--link]\n",
            "       plangraph spec render KEY [--strict] [--head SHA] [--round N] [--findings FILE]\n",
            "       plangraph spec claim PROJECT:KEY\n",
            "       plangraph spec starts [--hours N]\n",
            "       plangraph spec prerequisites-report --rev REV --snapshot FILE\n",
            "       plangraph spec batch check KEY..."
        )
        .into()),
    };
    match result {
        Ok(references) => {
            println!("{references}");
            0
        }
        Err(error) => {
            eprintln!("spec: {error}");
            2
        }
    }
}

/// Send one request of the spec gate with the Keeper settings of this command.
fn gate(
    env: &BTreeMap<String, String>,
    body: serde_json::Value,
) -> Result<serde_json::Value, String> {
    pg_worker_core::spec_gate::call(|name| env.get(name).map(Into::into), &body)
}

/// Edit both references with the snapshot sequence as the note's concurrency guard.
fn link(keeper: &impl Transport, key: &str, refs: &serde_json::Value) -> Result<(), String> {
    let snapshot = keeper.call(
        "snapshot?fmt=json&open=1&fields=state,design_ref,note&blocks=items",
        None,
    )?;
    let item = snapshot["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["key"] == key && item["state"] == "open")
        })
        .ok_or_else(|| format!("Keeper lacks an open item {key}"))?;
    let old_note = match item.get("note") {
        Some(serde_json::Value::Null) => "",
        Some(serde_json::Value::String(note)) => note,
        _ => {
            return Err(format!(
                "Keeper snapshot lacks the definition note for {key}"
            ))
        }
    };
    let source = format!("plan_source: {}", refs["plan_source"].as_str().unwrap());
    let mut lines = old_note
        .lines()
        .filter(|line| !line.starts_with("plan_source: "))
        .collect::<Vec<_>>();
    lines.push(&source);
    let note = lines.join("\n");
    if item["design_ref"] != refs["design_ref"] || old_note != note {
        let base_seq = snapshot["head_seq"]
            .as_u64()
            .ok_or("Keeper snapshot lacks the definition sequence")?;
        let mut fields = serde_json::json!({"design_ref": refs["design_ref"], "note": note});
        let sources = old_note
            .lines()
            .filter(|line| line.starts_with("plan_source: "))
            .collect::<Vec<_>>();
        if !sources.is_empty() && sources != [source.as_str()] {
            fields["replace_note"] = serde_json::Value::Bool(true);
        }
        keeper.call(
            "apply_ops?fmt=json",
            Some(serde_json::json!({"base_seq": base_seq, "ops": [{
                "op": "edit", "key": key, "fields": fields
            }]})),
        )?;
    }
    Ok(())
}

/// Split a qualified Keeper key and require a safe single filename stem.
fn key_parts(key: &str) -> Result<(&str, &str), String> {
    let (project, id) = key.split_once(':').ok_or("expected PROJECT:KEY")?;
    if !pg_worker_core::run::record::valid_item_key(key) || !safe_stem(id) {
        return Err("item key cannot name a spec set".into());
    }
    Ok((project, id))
}

/// The spec tools' card loader, for the gate that asks whether a card parses.
#[cfg(unix)]
pub(crate) fn load_card(card: &str) -> Result<(), String> {
    packet::load_card(card).map(drop)
}

/// Accept a simple item ID that names exactly one spec set.
fn safe_stem(id: &str) -> bool {
    !matches!(id, "" | "." | "..")
        && id.len() <= 180
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// Check for a normal slash-separated repository path suitable for a TSV field.
fn relative_path(path: &str) -> bool {
    pg_worker_core::review_split::valid_diff_path(path)
        && !path.contains(['\\', ':'])
        && path.trim() == path
        && !path.split('/').any(|part| part.is_empty() || part == ".")
}

/// Accept a full Git object ID for a pinned commit.
fn full_sha(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::link;
    use crate::feeder::Transport;
    use serde_json::{json, Value};
    use std::cell::RefCell;

    struct Fake {
        note: &'static str,
        sent: RefCell<Value>,
    }

    impl Transport for Fake {
        fn call(&self, _: &str, body: Option<Value>) -> Result<Value, String> {
            let Some(body) = body else {
                return Ok(json!({"head_seq":1,
                    "items":[{"key":"demo:A", "state":"open", "note":self.note}]}));
            };
            *self.sent.borrow_mut() = body["ops"][0]["fields"].clone();
            Ok(json!({}))
        }
    }

    #[test]
    fn a_link_declares_a_replacement_only_when_it_drops_a_line() {
        let references = json!({"design_ref":"docs/specs/A.md", "plan_source":"plan.yaml#A"});
        for (note, replaces) in [
            ("", false),
            ("kept", false),
            ("kept\nplan_source: plan.yaml#A", false),
            ("plan_source: old.yaml#A", true),
        ] {
            let keeper = Fake {
                note,
                sent: RefCell::default(),
            };
            link(&keeper, "demo:A", &references).unwrap();
            let sent = keeper.sent.borrow();
            assert_eq!(sent.get("replace_note").is_some(), replaces, "{note}");
        }
    }
}
