//! Select with completed run evidence bound to a head or tree.
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

static LAND_AUTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\Aattempt \S+ evidence run ([0-9]+) attempt ([0-9]+)\z").unwrap()
});
static CI_FULL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\Arun ([0-9]+) attempt ([0-9]+) tree ([0-9a-f]{40})\z").unwrap());
static TRAIN_CI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A([0-9a-f]{40}) pr ([1-9][0-9]*) run ([1-9][0-9]*) attempt [1-9][0-9]*\z")
        .unwrap()
});

/// Select the newest recorded GitHub status in a context by its numeric ID.
fn newest<'a>(statuses: &'a [Value], context: &str) -> Option<&'a Value> {
    statuses
        .iter()
        .filter(|value| value["context"] == context)
        .fold(None, |best: Option<&Value>, current| {
            let id = |value: &Value| value["id"].as_u64().unwrap_or_default();
            if best.is_none_or(|best| id(current) > id(best)) {
                Some(current)
            } else {
                best
            }
        })
}

/// Require matching trusted authorization and successful full evidence for a pushed commit.
pub(super) fn landing(statuses: &[Value], tree: &str, creator_id: u64) -> Option<String> {
    if creator_id == 0 || tree.is_empty() {
        return None;
    }
    let auth = newest(statuses, "land-auth")?;
    let full = newest(statuses, "ci-full")?;
    if auth["state"] != "success"
        || full["state"] != "success"
        || auth["creator"]["id"].as_u64() != Some(creator_id)
    {
        return None;
    }
    let auth = LAND_AUTH.captures(auth["description"].as_str()?)?;
    let full = CI_FULL.captures(full["description"].as_str()?)?;
    (auth[1] == full[1] && auth[2] == full[2] && full[3] == *tree)
        .then(|| format!("{} attempt {}", &auth[1], &auth[2]))
}

/// Return a finished full run of this workflow for the exact merge commit and PR.
pub(super) fn duplicate<'a>(
    statuses: &'a [Value],
    merge: &str,
    pr: u64,
    run: u64,
) -> Option<&'a str> {
    if pr == 0 || run == 0 {
        return None;
    }
    for status in statuses {
        if status["context"] != "train-ci" || status["creator"]["login"] != "github-actions[bot]" {
            continue;
        }
        if let Some(receipt) = status["description"]
            .as_str()
            .and_then(|text| TRAIN_CI.captures(text))
        {
            if receipt[1] == *merge
                && receipt[2].parse() == Ok(pr)
                && receipt[3].parse::<u64>().ok()? != run
            {
                return status["state"]
                    .as_str()
                    .filter(|state| matches!(*state, "success" | "failure"));
            }
        }
    }
    None
}

/// Format the evidence posted for a full run whose tested tree equals its head tree.
pub(super) fn describe(run: &str, attempt: &str, tested: &str, head: &str) -> Option<String> {
    (!tested.is_empty() && tested == head)
        .then(|| format!("run {run} attempt {attempt} tree {tested}"))
}
