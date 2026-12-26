//! Submit native Keeper writes with the router profile.
use super::{profile_env, SiteConfig, TIMEOUT_EXIT};
use crate::feeder::{SlowKeeper, Transport, KEEPER_TIMEOUT};
use serde_json::{json, Map, Value};
use std::path::Path;

const USAGE: &str =
    "usage: plangraph keeper --as router evidence --router KEY --kind KIND [--ref JSON | evidence flags]";
const LIFT_USAGE: &str = "usage: plangraph keeper --as router lift --answer SEQ [KEY...]
       plangraph keeper --as router lift-list QUESTION [--option ID KEY...]";

/// Select the router-only form and keep normal claimant evidence on its existing path.
pub(in crate::site) fn evidence(
    home: &Path,
    cfg: &SiteConfig,
    role: &str,
    args: &[String],
) -> Option<Result<i32, String>> {
    let args = match args {
        [json, rest @ ..] if json == "--json" => rest,
        _ => args,
    };
    let [verb, flags @ ..] = args else {
        return None;
    };
    if verb != "evidence"
        || !flags
            .iter()
            .take_while(|flag| *flag != "--")
            .any(|flag| flag == "--router" || flag.starts_with("--router="))
    {
        return None;
    }
    Some((|| {
        if role != "router" {
            return Err("router_profile_required: evidence --router requires --as router".into());
        }
        send(
            home,
            cfg,
            role,
            "add_evidence_router",
            evidence_body(flags)?,
        )
    })())
}

/// Select `lift` and `lift-list`, the writes of the owner's lift list and its effect.
pub(in crate::site) fn lift(
    home: &Path,
    cfg: &SiteConfig,
    role: &str,
    args: &[String],
) -> Option<Result<i32, String>> {
    let args = match args {
        [json, rest @ ..] if json == "--json" => rest,
        _ => args,
    };
    let [verb, flags @ ..] = args else {
        return None;
    };
    if verb != "lift" && verb != "lift-list" {
        return None;
    }
    Some((|| {
        if role != "router" {
            return Err(format!(
                "router_profile_required: {verb} requires --as router"
            ));
        }
        send(home, cfg, role, verb, lift_body(verb, flags)?)
    })())
}

/// Post one router write under the profile's time limit and print the reply.
pub(super) fn send(
    home: &Path,
    cfg: &SiteConfig,
    role: &str,
    verb: &str,
    body: Value,
) -> Result<i32, String> {
    let (env, timeout) = profile_env(home, cfg, role)?;
    let max_time_secs =
        u32::try_from(timeout.as_secs()).map_err(|_| "keeper timeout out of range")?;
    if max_time_secs == 0 {
        return Ok(TIMEOUT_EXIT);
    }
    match (SlowKeeper {
        env: &env,
        max_time_secs,
    })
    .call(verb, Some(body))
    {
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

/// The body of `lift` or `lift-list` from its arguments.
fn lift_body(verb: &str, args: &[String]) -> Result<Value, String> {
    let flag = if verb == "lift" {
        "--answer"
    } else {
        "--option"
    };
    let mut value = None;
    let mut names = Vec::new();
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        if arg == "--json" {
            continue;
        }
        let (name, inline) = arg
            .split_once('=')
            .map_or((arg, None), |(name, value)| (name, Some(value)));
        if name == flag {
            let given = inline
                .or_else(|| args.next())
                .filter(|value| !value.is_empty() && !value.starts_with("--"))
                .ok_or(LIFT_USAGE)?;
            if value.replace(given).is_some() {
                return Err(format!("duplicate option {flag}"));
            }
        } else if arg.starts_with('-') || arg.is_empty() {
            return Err(LIFT_USAGE.into());
        } else {
            names.push(arg);
        }
    }
    if verb == "lift" {
        let answer: i64 = value
            .and_then(|answer| answer.parse().ok())
            .ok_or(LIFT_USAGE)?;
        return Ok(json!({"answer": answer, "keys": names}));
    }
    let [question, keys @ ..] = names.as_slice() else {
        return Err(LIFT_USAGE.into());
    };
    // Only the removal of a list, which holds no key, names no option.
    if value.is_none() != keys.is_empty() {
        return Err(LIFT_USAGE.into());
    }
    Ok(json!({"key": question, "option": value, "keys": keys}))
}

/// Encode the existing Keeper route's reference object from JSON or CLI fields.
fn evidence_body(args: &[String]) -> Result<Value, String> {
    let mut key = None;
    let mut kind = None;
    let mut inline_ref = None;
    let mut fields = Map::new();
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        if arg == "--json" {
            continue;
        }
        let (flag, inline) = arg
            .split_once('=')
            .map_or((arg, None), |(flag, val)| (flag, Some(val)));
        let value = inline
            .or_else(|| args.next())
            .filter(|value| !value.is_empty() && !value.starts_with("--"))
            .ok_or(USAGE)?;
        let slot = match flag {
            "--router" => &mut key,
            "--kind" => &mut kind,
            "--ref" => &mut inline_ref,
            _ => {
                let field = match flag {
                    "--commit" => "commit",
                    "--decision" => "id",
                    "--run" => "run_id",
                    "--task" => "task_id",
                    "--project" => "project_id",
                    "--template" => "template",
                    "--host" => "host",
                    "--writer" => "writer",
                    _ => return Err(USAGE.into()),
                };
                if fields.insert(field.into(), json!(value)).is_some() {
                    return Err(format!("duplicate evidence option {flag}"));
                }
                continue;
            }
        };
        if slot.replace(value).is_some() {
            return Err(format!("duplicate evidence option {flag}"));
        }
    }
    let (Some(key), Some(kind)) = (key, kind) else {
        return Err(USAGE.into());
    };
    if let Some(reference) = inline_ref {
        if !fields.is_empty() {
            return Err("use either --ref or evidence field options".into());
        }
        fields = serde_json::from_str(reference).map_err(|_| "--ref must be a JSON object")?;
    }
    Ok(json!({"key":key,"kind":kind,"ref":fields}))
}

#[cfg(test)]
mod tests {
    use super::{json, lift, lift_body, SiteConfig};
    use std::path::Path;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn lift_and_lift_list_take_their_arguments_and_no_others() {
        for (line, body) in [
            ("lift --answer 7", json!({"answer": 7, "keys": []})),
            (
                "lift --answer=7 demo:A demo:B",
                json!({"answer": 7, "keys": ["demo:A", "demo:B"]}),
            ),
            (
                "lift-list demo:Q --option yes demo:A",
                json!({"key": "demo:Q", "option": "yes", "keys": ["demo:A"]}),
            ),
            (
                "lift-list demo:Q",
                json!({"key": "demo:Q", "option": null, "keys": []}),
            ),
        ] {
            let args = words(line);
            assert_eq!(lift_body(&args[0], &args[1..]).unwrap(), body, "{line}");
        }
        for line in [
            "lift",
            "lift demo:A",
            "lift --answer seven",
            "lift --answer 7 --answer 8",
            "lift --answer 7 --all",
            "lift-list",
            "lift-list --option yes",
            "lift-list demo:Q demo:A",
            "lift-list demo:Q --option yes",
        ] {
            let args = words(line);
            assert!(lift_body(&args[0], &args[1..]).is_err(), "{line}");
        }
    }

    #[test]
    fn only_the_router_profile_lifts() {
        let cfg = SiteConfig::default();
        let home = Path::new("/nonexistent");
        let refused = lift(home, &cfg, "l1", &words("lift --answer 7"));
        assert!(refused
            .unwrap()
            .unwrap_err()
            .starts_with("router_profile_required:"));
        assert!(lift(home, &cfg, "router", &words("show demo:A")).is_none());
    }
}
