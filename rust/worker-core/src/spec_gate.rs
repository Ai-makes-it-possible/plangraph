//! The question of every writer start outside a claim: may these items start? The Keeper answers,
//! counts and applies the project's mode (PLAN-CLAIM-GATE); this is the one call to it.

use crate::run::record::{normalize_item_key, valid_item_key};
use serde_json::{json, Value};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::Write,
    process::{Command, Stdio},
    time::Duration,
};

/// Leaves room for the lane guard inside the launch boundary's 60-second limit, and is longer
/// than the Keeper's own deadline for a start.
const TIMEOUT: Duration = Duration::from_secs(10);
/// The claim budget of a Keeper that names none, and the margin for the write after it.
const CLAIM_BUDGET_S: f64 = 30.0;
const CLAIM_MARGIN_S: f64 = 15.0;

/// The item keys of a writer start, by the rule its run record takes: one key of its own
/// (`item_key`, else `item`, else `inherited` from `PLANGRAPH_SPAWN_ITEM`) and the members of a
/// batch card, in the recorded form (no repeated project prefix). An alias the start does not use
/// is never asked.
pub fn start_keys(card: &Value, inherited: Option<String>) -> Vec<String> {
    let own = [&card["item_key"], &card["item"]]
        .into_iter()
        .find(|value| !value.is_null() && value.as_str() != Some(""))
        .map_or(inherited, |value| value.as_str().map(str::to_owned));
    let members = card["item_keys"].as_array().into_iter().flatten();
    let mut keys = Vec::new();
    for key in own
        .into_iter()
        .chain(members.filter_map(Value::as_str).map(str::to_owned))
    {
        let recorded = normalize_item_key(&key);
        if valid_item_key(&key) && !keys.contains(&recorded) {
            keys.push(recorded);
        }
    }
    keys
}

/// Card field: the keys the Keeper answered where the launch entered, so that a computer it is
/// forwarded to does not ask about them again. Set, even empty, by every entry with a Keeper.
const ASKED: &str = "spec_gate_asked";
/// Card and record field: what the gate said about the start. A refused launch goes nowhere.
const NOTICE: &str = "spec_gate_notice";

/// Ask for a writer start of `keys` on `path` with the Keeper settings the program runs with;
/// `Err` is the refusal of the Keeper. A start that goes on returns, and prints, the lines its
/// launcher has to see. Without `PG_URL` there is no Keeper to ask, which the lane guard reports.
pub fn admit(
    settings: impl Fn(&str) -> Option<OsString>,
    keys: &[String],
    path: &str,
) -> Result<Vec<String>, String> {
    if keys.is_empty() || settings("PG_URL").is_none() {
        return Ok(Vec::new());
    }
    ask(settings, keys, path).map(|(lines, _)| lines)
}

/// Drop what a caller's card claims to have been answered: an entry asks for itself.
pub fn forget(card: &mut Value) {
    if let Some(fields) = card.as_object_mut() {
        fields.remove(ASKED);
        fields.remove(NOTICE);
    }
}

/// `admit` for a launch card: ask about the `keys` it carries no answer for and put the answer on
/// it. A card from a gated entry on a computer without a Keeper records those keys as `unknown`.
pub fn admit_card(
    settings: impl Fn(&str) -> Option<OsString>,
    card: &mut Value,
    keys: &[String],
    path: &str,
) -> Result<(), String> {
    let carried = card.get(ASKED).is_some();
    let mut asked = texts(&card[ASKED]);
    let open: Vec<String> = keys
        .iter()
        .filter(|key| !asked.contains(key))
        .cloned()
        .collect();
    let (lines, answered) = if settings("PG_URL").is_some() {
        if open.is_empty() {
            (Vec::new(), true)
        } else {
            ask(settings, &open, path)?
        }
    } else if carried && !open.is_empty() {
        let keys = open.join(", ");
        let line = format!("spec gate: unknown (no Keeper here for {keys}); the start goes on");
        eprintln!("{line}");
        (vec![line], false)
    } else {
        return Ok(());
    };
    if answered {
        asked.extend(open);
    }
    card[ASKED] = json!(asked);
    if !lines.is_empty() {
        let mut said = texts(&card[NOTICE]);
        said.extend(lines);
        card[NOTICE] = json!(said);
    }
    Ok(())
}

/// The strings of a JSON list.
fn texts(list: &Value) -> Vec<String> {
    let entries = list.as_array().into_iter().flatten();
    entries
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// One question to the Keeper: the lines for the launcher and whether it answered. A Keeper that
/// cannot (unreachable or without the gate) is `unknown`: the mode of the project is known to the
/// Keeper alone.
fn ask(
    settings: impl Fn(&str) -> Option<OsString>,
    keys: &[String],
    path: &str,
) -> Result<(Vec<String>, bool), String> {
    let (lines, answered, refused) = match call(settings, &json!({"keys": keys, "path": path})) {
        Ok(reply) => {
            let lines: Vec<String> = texts(&reply["notices"])
                .iter()
                .map(|notice| format!("spec gate notice: {notice}"))
                .collect();
            (lines, true, reply["refused"].as_str().map(str::to_owned))
        }
        Err(why) => (
            vec![format!("spec gate: unknown ({why}); the start goes on")],
            false,
            None,
        ),
    };
    lines.iter().for_each(|line| eprintln!("{line}"));
    refused.map_or(Ok((lines, answered)), Err)
}

/// POST `body` to the gate of the Keeper that `PG_URL` of `settings` names. A claim for spec
/// work waits as long as any claim does.
pub fn call(settings: impl Fn(&str) -> Option<OsString>, body: &Value) -> Result<Value, String> {
    let url = settings("PG_URL")
        .and_then(|url| url.into_string().ok())
        .ok_or("PG_URL unset")?;
    let url = url.trim_end_matches('/');
    let token = settings("PG_TOKEN_FILE").ok_or("PG_TOKEN_FILE unset")?;
    let limit = time_limit(body, || {
        request(&token, &[], &format!("{url}/v1/health"), TIMEOUT).ok()
    });
    let body = body.to_string();
    let args = [
        "--fail-with-body",
        "--header",
        "Content-Type: application/json",
        "--data-raw",
        &body,
    ];
    request(
        &token,
        &args,
        &format!("{url}/v1/spec_gate?fmt=json"),
        limit,
    )
}

/// The client's wait for `body`: a claim takes the claim budget the Keeper's health names.
fn time_limit(body: &Value, health: impl FnOnce() -> Option<Value>) -> Duration {
    if body.get("claim_for_spec").is_none() {
        return TIMEOUT;
    }
    let budget = health()
        .and_then(|health| health["claim_preflight_s"].as_f64())
        .filter(|seconds| *seconds > 0.0)
        .unwrap_or(CLAIM_BUDGET_S);
    Duration::from_secs_f64(budget.min(86_400.0) + CLAIM_MARGIN_S)
}

/// One Keeper request with `curl`, the authorization header carried on stdin. The error is the
/// Keeper's own message where the reply holds one.
pub fn request(
    token_file: &OsStr,
    args: &[&str],
    endpoint: &str,
    timeout: Duration,
) -> Result<Value, String> {
    let token = fs::read_to_string(token_file).map_err(|_| "keeper token file unreadable")?;
    let token = token.trim();
    if token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.=+/".contains(&b))
    {
        return Err("invalid keeper token".into());
    }
    let mut child = Command::new("curl")
        .args(["-q", "--silent", "--max-time"])
        .arg(format!("{:.3}", timeout.as_secs_f64()))
        .args(["--proto", "=http,https", "--globoff", "--config", "-"])
        .args(args)
        .arg("--")
        .arg(endpoint)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "cannot execute curl")?;
    child
        .stdin
        .take()
        .ok_or("curl stdin unavailable")?
        .write_all(format!("header = \"Authorization: Bearer {token}\"\n").as_bytes())
        .map_err(|_| "keeper request failed")?;
    let out = child
        .wait_with_output()
        .map_err(|_| "keeper request failed")?;
    let reply = serde_json::from_slice::<Value>(&out.stdout);
    if !out.status.success() {
        let message = reply.ok().and_then(|reply| {
            reply["msg"]
                .as_str()
                .map(|message| format!("keeper refused: {message}"))
        });
        return Err(message.unwrap_or_else(|| "keeper unreachable".into()));
    }
    reply.map_err(|_| "keeper returned invalid JSON".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_asks_its_one_key_and_its_batch_members() {
        let inherited = || Some("demo:ENV".to_owned());
        for (card, expected) in [
            (json!({}), vec!["demo:ENV"]),
            (json!({"item_key":"", "item":null}), vec!["demo:ENV"]),
            (
                json!({"item_key":"demo:A", "item":"demo:OLD"}),
                vec!["demo:A"],
            ),
            (json!({"item":"demo:OLD"}), vec!["demo:OLD"]),
            (json!({"item_key":"not a key"}), vec![]),
            (
                json!({"item_key":"demo:demo:A", "item_keys":["demo:A"]}),
                vec!["demo:A"],
            ),
            (
                json!({"item_key":"demo:A", "item_keys":["demo:A", "demo:B"]}),
                vec!["demo:A", "demo:B"],
            ),
        ] {
            assert_eq!(start_keys(&card, inherited()), expected, "{card}");
        }
    }

    #[test]
    fn a_forwarded_card_is_not_asked_again_and_says_what_it_cannot_ask() {
        let nothing = |_: &str| None;
        let keys = ["demo:A".to_owned(), "demo:B".to_owned()];
        // No entry asked and no Keeper here: the card stays as it is.
        let mut card = json!({});
        admit_card(nothing, &mut card, &keys, "spawner").unwrap();
        assert_eq!(card, json!({}));
        let mut card = json!({"spec_gate_asked":["demo:A"], "spec_gate_notice":["earlier"]});
        admit_card(nothing, &mut card, &keys, "spawner").unwrap();
        assert_eq!(
            card,
            json!({"spec_gate_asked":["demo:A"], "spec_gate_notice":["earlier",
                "spec gate: unknown (no Keeper here for demo:B); the start goes on"]})
        );
        // Every key answered: nothing is asked, even with a Keeper that nothing listens for.
        let answered = json!({"spec_gate_asked":["demo:A", "demo:B"]});
        let mut card = answered.clone();
        let keeper = |name: &str| (name == "PG_URL").then(|| "http://127.0.0.1:1".into());
        admit_card(keeper, &mut card, &keys, "spawner").unwrap();
        assert_eq!(card, answered);
        forget(&mut card);
        assert_eq!(card, json!({}));
    }

    #[test]
    fn a_claim_for_spec_waits_the_claim_budget_and_a_start_ten_seconds() {
        let claim = json!({"claim_for_spec":"demo:A"});
        let named = || Some(json!({"claim_preflight_s": 60}));
        assert_eq!(time_limit(&claim, named), Duration::from_secs(75));
        assert_eq!(time_limit(&claim, || None), Duration::from_secs(45));
        assert_eq!(
            time_limit(&json!({"keys":["demo:A"]}), named),
            Duration::from_secs(10)
        );
    }
}
