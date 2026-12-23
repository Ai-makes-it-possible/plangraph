//! Request the scoped Keeper deployment read model.
use super::{Env, SlowKeeper, Transport};
use serde_json::Value;
use std::fmt::Write;

/// Read one scoped report using the existing authenticated Keeper transport.
pub fn read(keeper: &dyn Transport, args: &[String]) -> Result<Value, String> {
    let mut json = false;
    let mut filters = std::collections::BTreeMap::new();
    let mut args = args.iter();
    while let Some(option) = args.next() {
        if option == "--json" && !json {
            json = true;
            continue;
        }
        let key = match option.as_str() {
            "--project" => "project",
            "--host" => "host",
            "--unit" => "unit",
            _ => return Err(format!("invalid undeployed option {option}")),
        };
        let value = args
            .next()
            .filter(|s| !s.is_empty() && !s.starts_with("--"))
            .ok_or_else(|| format!("{option} requires a value"))?;
        if filters.insert(key, value).is_some() {
            return Err(format!("repeated undeployed option {option}"));
        }
    }
    if !json {
        return Err("--undeployed requires --json".into());
    }
    let mut query = String::from("undeployed?fmt=json");
    for (key, value) in filters {
        let _ = write!(query, "&{key}=");
        for byte in value.bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                query.push(char::from(byte));
            } else {
                let _ = write!(query, "%{byte:02X}");
            }
        }
    }
    keeper.call(&query, None)
}

/// Render the server's scoped report as one JSON value.
pub(super) fn run(env: &Env, args: &[String]) -> i32 {
    match read(
        &SlowKeeper {
            env,
            max_time_secs: 20,
        },
        args,
    ) {
        Ok(report) => {
            println!("{report}");
            0
        }
        Err(error) => {
            eprintln!("merge-close: {error}");
            1
        }
    }
}
