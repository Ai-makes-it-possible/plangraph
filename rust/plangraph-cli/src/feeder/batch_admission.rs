//! Shared admission policy for explicit writer batch rosters.
use super::{adapters::Keeper, selection, specs, Env, Task, Transport};
use pg_worker_core::run::record::{normalize_item_key, valid_item_key};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::{Read, Seek, Write},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

pub(super) const MIN_ITEMS: usize = 5;
pub(super) const MAX_ITEMS: usize = 20;
const USAGE: &str = "usage: plangraph batch admit [--repo PATH] (spawn card on stdin)";

/// Use the spawner's run-scope guard at the CLI batch boundary before choosing a worker.
fn check_native_duplicate(env: &Env, repo: &Path, card: &Value) -> Result<(), String> {
    let unreadable = |_| "native batch admission unavailable".to_owned();
    let mut input = tempfile::tempfile().map_err(unreadable)?;
    write!(input, "{}", serde_json::json!({"card":card})).map_err(unreadable)?;
    input.rewind().map_err(unreadable)?;
    let mut command = Command::new("pg-spawnd");
    command
        .current_dir(repo)
        .envs(env)
        .args(["native-writer-policy", "duplicate-batch"])
        .stdin(input);
    let deadline = Instant::now() + Duration::from_secs(10);
    let output = pg_worker_core::host_command::capture_until(
        &mut command,
        Some((deadline, deadline)),
        &mut false,
        false,
        Ok,
    )
    .map_err(unreadable)?;
    let unavailable = "native batch admission unavailable";
    if !output.status.success() {
        return Err(unavailable.into());
    }
    let receipt: Value = serde_json::from_slice(&output.stdout).map_err(|_| unavailable)?;
    if receipt["admitted"] != true {
        return Err(receipt["error"].as_str().unwrap_or(unavailable).into());
    }
    Ok(())
}

/// Run one bounded evidence query in the repository; None when it gave no answer.
fn query(env: &Env, repo: &Path, program: &str, args: &[&str]) -> Option<Vec<u8>> {
    let mut command = Command::new(program);
    command
        .current_dir(repo)
        .envs(env)
        .args(args)
        .stdin(std::process::Stdio::null());
    let deadline = Instant::now() + Duration::from_secs(20);
    pg_worker_core::host_command::capture_until(
        &mut command,
        Some((deadline, deadline)),
        &mut false,
        false,
        Ok,
    )
    .ok()
    // `status` of a failed run exits non-zero and still prints its record.
    .map(|output| output.stdout)
}

/// A card is a fix round when it names a writer run to resume that holds its items, or an open
/// pull request whose Plan-Item trailers are exactly its items. A reason text is not evidence.
fn fix_round(
    env: &Env,
    repo: &Path,
    card: &Value,
    keys: &BTreeSet<String>,
) -> Result<bool, String> {
    if let Some(id) = card["resume_run"].as_str() {
        if !pg_worker_core::run::record::valid_run_id(id) {
            return Ok(false);
        }
        let row: Value = query(env, repo, "pg-spawnd", &["status", id])
            .and_then(|stdout| serde_json::from_slice(&stdout).ok())
            .unwrap_or_default();
        let held: BTreeSet<_> = row["item_keys"]
            .as_array()
            .into_iter()
            .flatten()
            .chain([&row["item_key"]])
            .filter_map(Value::as_str)
            .map(normalize_item_key)
            .collect();
        let writer = matches!(
            row["role"].as_str(),
            None | Some("implement" | "writer" | "fix")
        );
        return Ok(row["run_id"] == id && writer && keys.is_subset(&held));
    }
    let Some(number) = card["pr"].as_u64().or_else(|| card["pr_number"].as_u64()) else {
        return Ok(false);
    };
    let remote = query(env, repo, "git", &["remote", "get-url", "origin"])
        .and_then(|stdout| String::from_utf8(stdout).ok())
        .ok_or("the repository has no origin")?;
    let slug = crate::ci_watch::github::repository(&remote)?;
    let read = |endpoint: String, pages: &[&str]| -> Result<Vec<Value>, String> {
        let mut args = vec!["api", endpoint.as_str()];
        args.extend(pages);
        let stdout = query(env, repo, "gh", &args).ok_or("GitHub gave no answer")?;
        serde_json::Deserializer::from_slice(&stdout)
            .into_iter::<Value>()
            .collect::<Result<_, _>>()
            .map_err(|_| "GitHub gave no answer".to_owned())
    };
    let pull = read(format!("repos/{slug}/pulls/{number}"), &[])?;
    if pull.first().is_none_or(|pull| pull["state"] != "open") {
        return Ok(false);
    }
    let pages = read(
        format!("repos/{slug}/pulls/{number}/commits?per_page=100"),
        &["--paginate"],
    )?;
    let items: BTreeSet<_> = pages
        .iter()
        .flat_map(|page| page.as_array().into_iter().flatten())
        .filter_map(|commit| commit["commit"]["message"].as_str())
        .flat_map(|message| crate::land::deploy_derive::trailers(message, "Plan-Item"))
        .map(|key| normalize_item_key(&key))
        .collect();
    Ok(items == *keys)
}

/// Validate and count distinct items before consulting evidence for a short-batch exception.
fn check(
    card: &Value,
    related: impl FnOnce(&BTreeSet<String>) -> Result<bool, String>,
    repairs: impl FnOnce(&BTreeSet<String>) -> Result<bool, String>,
) -> Result<(), String> {
    let keys: BTreeSet<_> = card["item_keys"]
        .as_array()
        .ok_or("batch card needs item_keys")?
        .iter()
        .map(|value| {
            value
                .as_str()
                .filter(|key| valid_item_key(key))
                .map(normalize_item_key)
                .ok_or("batch item_keys must contain only qualified item keys")
        })
        .collect::<Result<_, _>>()?;
    let count = keys.len();
    if (MIN_ITEMS..=MAX_ITEMS).contains(&count) {
        return Ok(());
    }
    if 0 < count && count < MIN_ITEMS {
        let reason = card["batch_reason"].as_str().unwrap_or_default().trim();
        if repairs(&keys)? || (reason == "no-related-ready-item" && !related(&keys)?) {
            return Ok(());
        }
    }
    Err(format!(
        "batch_size: {count} items, {MIN_ITEMS} to {MAX_ITEMS} required"
    ))
}

/// Read authoritative roster members, then use feeder scope matching on eligible Keeper rows.
fn related_ready(
    keeper: &impl Transport,
    repo: &Path,
    keys: &BTreeSet<String>,
) -> Result<bool, String> {
    let project = keys
        .first()
        .and_then(|key| key.split_once(':'))
        .ok_or("empty batch")?
        .0;
    if keys
        .iter()
        .any(|key| key.split_once(':').map(|pair| pair.0) != Some(project))
    {
        return Err("batch_size: no-related-ready-item requires one Keeper project".into());
    }
    let ready = super::form::ready_for_project(keeper, project)?;
    let snapshot = keeper.call("snapshot?fmt=json", None)?;
    let rows = snapshot["items"]
        .as_array()
        .ok_or("Keeper snapshot missing items")?;
    let scope = |mut task: Task| -> Result<Task, String> {
        if let Some(files) = specs::write_set(repo, &task.key)? {
            task.files = files;
        }
        Ok(task)
    };
    let batch = keys
        .iter()
        .map(|key| {
            let row = rows
                .iter()
                .find(|row| row["key"].as_str() == Some(key.as_str()))
                .ok_or_else(|| format!("Keeper snapshot missing {key}"))?;
            scope(selection::decode_task(row)?)
        })
        .collect::<Result<Vec<_>, String>>()?;
    selection::validate_ready(&ready)?;
    for row in ready["items"].as_array().expect("validated ready items") {
        selection::decode_task(row)?;
    }
    for item in selection::eligible(&ready, &[]).expect("validated ready response") {
        if !keys.contains(item.key.as_str()) && selection::related(&scope(item)?, &batch) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Validate the spawn card from stdin and return a refusal before placement.
pub fn run(env: &Env, args: &[String]) -> i32 {
    let result: Result<(), String> = (|| {
        let repo = match args {
            [] => Path::new("."),
            [flag, path] if flag == "--repo" => Path::new(path),
            _ => return Err(USAGE.into()),
        };
        let mut input = Vec::new();
        const MAX_CARD_BYTES: u64 = 256 * 1024;
        std::io::stdin()
            .take(MAX_CARD_BYTES + 1)
            .read_to_end(&mut input)
            .map_err(|_| "cannot read batch card")?;
        if input.len() as u64 > MAX_CARD_BYTES {
            return Err("batch card exceeds size limit".into());
        }
        let card: Value = serde_json::from_slice(&input).map_err(|_| "invalid batch card JSON")?;
        check(
            &card,
            |keys| {
                related_ready(&Keeper { env }, repo, keys).map_err(|error| {
                    format!("batch_size: cannot verify related ready items: {error}")
                })
            },
            |keys| {
                fix_round(env, repo, &card, keys)
                    .map_err(|error| format!("batch_size: cannot verify the fix round: {error}"))
            },
        )?;
        if card["run_kind"] == "native-codex" {
            check_native_duplicate(env, repo, &card)?;
        }
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct KeeperFixture(Value);

    /// Aliases for the same item cannot fill an undersized batch.
    #[test]
    fn count_uses_canonical_item_keys() {
        let card = json!({"item_keys":["demo:A","demo:demo:A","demo:B","demo:C","demo:D"]});
        assert_eq!(
            check(
                &card,
                |_| unreachable!("no Keeper exception requested"),
                |_| Ok(false)
            ),
            Err("batch_size: 4 items, 5 to 20 required".into())
        );
    }

    impl Transport for KeeperFixture {
        fn call(&self, verb: &str, _: Option<Value>) -> Result<Value, String> {
            match verb {
                "ready?fmt=json&all=1&agent=1&project=demo" => Ok(self.0.clone()),
                "snapshot?fmt=json" => {
                    Ok(json!({"items":[{"key":"demo:BATCH-0","files":["src/lib.rs"]}]}))
                }
                _ => Err("unexpected Keeper query".into()),
            }
        }
    }

    /// Check both key area and shared paths, including an empty ready inventory.
    #[test]
    fn short_batch_exception_requires_no_related_ready_item() {
        let repo = tempfile::tempdir().unwrap();
        let card = json!({"item_keys":["demo:BATCH-0"],"batch_reason":"no-related-ready-item"});
        for row in [
            json!({"key":"demo:BATCH-1"}),
            json!({"key":"demo:OTHER-1","files":["src/lib.rs"]}),
        ] {
            let keeper = KeeperFixture(json!({"items":[row]}));
            assert_eq!(
                check(
                    &card,
                    |keys| related_ready(&keeper, repo.path(), keys),
                    |_| Ok(false)
                ),
                Err("batch_size: 1 items, 5 to 20 required".into())
            );
        }
        let keeper = KeeperFixture(json!({"items":[]}));
        assert!(check(
            &card,
            |keys| related_ready(&keeper, repo.path(), keys),
            |_| Ok(false)
        )
        .is_ok());
    }

    #[test]
    fn merged_work_cannot_supply_a_related_ready_item() {
        let repo = tempfile::tempdir().unwrap();
        let keeper = KeeperFixture(json!({"items":[
            {"key":"demo:BATCH-1","merged_on_default":true}
        ]}));
        let keys = BTreeSet::from(["demo:BATCH-0".to_owned()]);
        assert!(!related_ready(&keeper, repo.path(), &keys).unwrap());
    }
}

/// A configured state directory reaches the duplicate check subprocess.
#[cfg(all(test, unix))]
#[test]
fn alpha_regression_batch_preflight_uses_effective_spawn_state() {
    let fixture = tempfile::tempdir().unwrap();
    let state = fixture.path().join("run-state");
    let path = std::env::join_paths(std::iter::once(fixture.path().to_owned()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap()
    .into_string()
    .unwrap();
    pg_worker_core::executable_test_support::write_private_executable(
        fixture.path().join("pg-spawnd"),
        "#!/bin/sh\n[ \"$PLANGRAPH_SPAWN_STATE\" = \"$FIXTURE_STATE\" ] || exit 1\nprintf '%s\\n' '{\"admitted\":false,\"error\":\"duplicate_batch: run-fixture\"}'\n",
    );
    let state = state.to_str().unwrap().to_owned();
    let env = Env::from([
        ("PATH".into(), path),
        ("PLANGRAPH_SPAWN_STATE".into(), state.clone()),
        ("FIXTURE_STATE".into(), state),
    ]);
    assert_eq!(
        check_native_duplicate(&env, fixture.path(), &serde_json::json!({})).unwrap_err(),
        "duplicate_batch: run-fixture"
    );
}
