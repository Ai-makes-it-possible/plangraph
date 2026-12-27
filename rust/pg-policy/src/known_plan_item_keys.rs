//! Membership check for commit trailers against a keeper key inventory.
use std::{collections::BTreeSet, env, fs};

const SNAPSHOT: &str = "PLANGRAPH_KEEPER_SNAPSHOT";
const EXPORT: &str = "PLANGRAPH_KEEPER_KEYS";

/// Read a trusted local snapshot, otherwise use the key list exported for CI.
fn inventory() -> Result<Option<BTreeSet<String>>, String> {
    if let Some(path) = env::var_os(SNAPSHOT) {
        let data = fs::read(path).map_err(|err| format!("{SNAPSHOT}: {err}"))?;
        let snapshot: serde_json::Value =
            serde_json::from_slice(&data).map_err(|err| format!("{SNAPSHOT}: {err}"))?;
        let items = snapshot["items"]
            .as_array()
            .ok_or_else(|| format!("{SNAPSHOT}: missing items array"))?;
        return items
            .iter()
            .map(|item| {
                item["key"]
                    .as_str()
                    .filter(|key| !key.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| format!("{SNAPSHOT}: item missing its key"))
            })
            .collect::<Result<_, _>>()
            .map(Some);
    }
    env::var_os(EXPORT)
        .map(|value| {
            let value = value
                .to_str()
                .ok_or_else(|| format!("{EXPORT}: expected UTF-8"))?;
            Ok(value.split_whitespace().map(str::to_owned).collect())
        })
        .transpose()
}

/// Use Git's final trailer parser, including trailers on merges.
fn violations(base: &str, head: &str, known: &BTreeSet<String>) -> Result<Vec<String>, String> {
    let log = super::git(&[
        "-c",
        pg_worker_core::writer_publish::TRAILER_SEPARATOR_CONFIG,
        "log",
        "--no-notes",
        "-z",
        "--format=%H%n%(trailers:key=Plan-Item,key=Plan-Item-Part,unfold=true)",
        "--end-of-options",
        &format!("{base}..{head}"),
        "--",
    ])?;
    let mut errors = Vec::new();
    for record in log.split_terminator('\0') {
        let mut lines = record.lines();
        let Some(sha) = lines.next() else { continue };
        for line in lines {
            let Some((trailer, key)) = pg_worker_core::writer_publish::plan_item_trailer(line)
                .map_err(|error| format!("{sha}: {error}"))?
            else {
                continue;
            };
            if !known.contains(key) {
                errors.push(format!("{sha}: {trailer}: unknown keeper key {key}"));
            }
        }
    }
    Ok(errors)
}

/// Reject unrecognized trailer keys when the caller supplies a trusted inventory.
pub(super) fn check_configured(base: &str, head: &str) -> Result<Vec<String>, String> {
    inventory()?.map_or_else(|| Ok(vec![]), |known| violations(base, head, &known))
}

/// Check an explicit commit-gate range. Require an inventory for direct requests.
pub(super) fn run(args: &[String]) -> Result<Vec<String>, String> {
    let [base, head] = args else {
        return Err("--known-plan-item-keys needs BASE HEAD".into());
    };
    let known = inventory()?.ok_or_else(|| format!("{SNAPSHOT} or {EXPORT} is required"))?;
    violations(base, head, &known)
}
