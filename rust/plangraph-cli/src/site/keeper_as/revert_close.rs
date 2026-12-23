//! Take false closes back: one item from the command line, or a tab-separated list.
use super::{profile_env, SiteConfig, TIMEOUT_EXIT};
use crate::feeder::{SlowKeeper, Transport, KEEPER_TIMEOUT};
use serde_json::{json, Value};
use std::path::Path;

const USAGE: &str = "usage: plangraph keeper --as router revert-close KEY D-NNN --reason TEXT | revert-close --from FILE";
const VERB: &str = "revert_close";

pub(in crate::site) fn revert_close(
    home: &Path,
    cfg: &SiteConfig,
    role: &str,
    args: &[String],
) -> Option<Result<i32, String>> {
    let args = match args {
        [json, rest @ ..] if json == "--json" => rest,
        _ => args,
    };
    match args.split_first() {
        Some((verb, rest)) if verb == "revert-close" => Some(submit(home, cfg, role, rest)),
        _ => None,
    }
}

fn submit(home: &Path, cfg: &SiteConfig, role: &str, args: &[String]) -> Result<i32, String> {
    if role != "router" {
        return Err("router_profile_required: revert-close requires --as router".into());
    }
    let (env, timeout) = profile_env(home, cfg, role)?;
    let max_time_secs =
        u32::try_from(timeout.as_secs()).map_err(|_| "keeper timeout out of range")?;
    if max_time_secs == 0 {
        return Ok(TIMEOUT_EXIT);
    }
    let keeper = SlowKeeper {
        env: &env,
        max_time_secs,
    };
    let send = |key: &str, decision: &str, reason: &str| {
        keeper.call(
            VERB,
            Some(json!({"key":key,"decision_id":decision,"reason":reason})),
        )
    };
    let (key, decision, reason) = match args {
        [flag, file] if flag == "--from" => return list(Path::new(file), send),
        [key, decision, flag, reason] if flag == "--reason" => (key, decision, reason.as_str()),
        [key, decision, reason] => (
            key,
            decision,
            reason.strip_prefix("--reason=").ok_or(USAGE)?,
        ),
        _ => return Err(USAGE.into()),
    };
    match send(key, decision, reason) {
        Ok(reply) => {
            println!("{reply}");
            Ok(0)
        }
        Err(error) if error == KEEPER_TIMEOUT => {
            eprintln!("{error}");
            Ok(TIMEOUT_EXIT)
        }
        Err(error) => Err(error),
    }
}

/// One request and one result line per input line; a refusal does not stop the rest. `unknown`
/// means no answer about the outcome arrived: repeating the list is safe.
fn list(
    file: &Path,
    send: impl Fn(&str, &str, &str) -> Result<Value, String>,
) -> Result<i32, String> {
    let text = std::fs::read_to_string(file)
        .map_err(|error| format!("cannot read the revert list: {error}"))?;
    let mut exit = 0;
    for (number, line) in text.lines().enumerate() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        let complete = fields.iter().all(|field| !field.trim().is_empty());
        let (&[key, decision, reason], true) = (fields.as_slice(), complete) else {
            println!(
                "{}\trefused\tline {}: expected KEY<TAB>D-NNN<TAB>REASON",
                fields[0],
                number + 1
            );
            exit = 1;
            continue;
        };
        match send(key, decision, reason) {
            Ok(reply) if reply["already"] == true => println!(
                "{key}\talready taken back\t{}; state {}",
                reply["msg"].as_str().unwrap_or_default(),
                reply["state"].as_str().unwrap_or("unknown")
            ),
            Ok(reply) => println!("{key}\treverted\tepoch {}", reply["epoch"]),
            Err(error) => {
                let outcome = if error.starts_with("item_refused:") {
                    "refused"
                } else {
                    "unknown"
                };
                println!("{key}\t{outcome}\t{error}");
                exit = 1;
            }
        }
    }
    Ok(exit)
}
