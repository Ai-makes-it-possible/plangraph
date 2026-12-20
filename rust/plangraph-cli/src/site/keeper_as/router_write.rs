//! Submit native Keeper writes with the router profile.
use super::{profile_env, SiteConfig, TIMEOUT_EXIT};
use crate::feeder::{SlowKeeper, Transport, KEEPER_TIMEOUT};
use serde_json::{json, Map, Value};
use std::path::Path;

const USAGE: &str =
    "usage: plangraph keeper --as router evidence --router KEY --kind KIND [--ref JSON | evidence flags]";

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
        let body = evidence_body(flags)?;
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
        .call("add_evidence_router", Some(body))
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
    })())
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
