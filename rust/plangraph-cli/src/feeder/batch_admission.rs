//! Shared admission policy for explicit writer batch rosters.
use super::{adapters::Keeper, backlog, runtime, selection, specs, Env, Task, Transport};
use pg_worker_core::run::record::{normalize_item_key, valid_item_key};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::{Read, Seek, Write},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

mod owner_incident;
use owner_incident::OwnerIncident;

pub(super) const MIN_ITEMS: usize = 5;
pub(super) const MAX_ITEMS: usize = 20;
/// The repository policy that holds the bound of open pull requests.
const POLICY: &str = "deploy/feeder/policy.toml";
const USAGE: &str =
    "usage: plangraph batch admit [--record-owner-incident] [--repo PATH] (spawn card on stdin)";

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

/// Check the size and identify any owner exception that needs authoritative verification.
fn check(
    card: &Value,
    related: impl FnOnce(&BTreeSet<String>) -> Result<bool, String>,
) -> Result<Option<OwnerIncident>, String> {
    let keys = roster(card)?;
    let count = keys.len();
    if let Some(exception) = card.get("batch_exception") {
        return OwnerIncident::parse(card, count, exception).map(Some);
    }
    let reason = card["batch_reason"].as_str().unwrap_or_default().trim();
    if (MIN_ITEMS..=MAX_ITEMS).contains(&count)
        || (0 < count
            && count < MIN_ITEMS
            && (reason
                .strip_prefix("fix-round:")
                .is_some_and(|detail| !detail.trim().is_empty())
                || (reason == "no-related-ready-item" && !related(&keys)?)))
    {
        return Ok(None);
    }
    Err(format!(
        "batch_size: {count} items, {MIN_ITEMS} to {MAX_ITEMS} required"
    ))
}

/// Admit the roster size of a card. A named pick must hold its exact booking, and its roster then
/// passes the same size and related-ready checks as every other card.
fn admit_size(
    card: &Value,
    recording: bool,
    authorize: impl FnOnce(&Value) -> Result<(), String>,
    related: impl FnOnce(&BTreeSet<String>) -> Result<bool, String>,
) -> Result<Option<OwnerIncident>, String> {
    if !recording && card.get("feeder_pick_run").is_some() {
        authorize(card)?;
    }
    check(card, related)
}

/// Normalize the roster once at the admission boundary.
fn roster(card: &Value) -> Result<BTreeSet<String>, String> {
    card["item_keys"]
        .as_array()
        .ok_or("batch card needs item_keys")?
        .iter()
        .map(|value| {
            value
                .as_str()
                .filter(|key| valid_item_key(key))
                .map(normalize_item_key)
                .ok_or_else(|| "batch item_keys must contain only qualified item keys".into())
        })
        .collect()
}

/// Ensure every explicit roster member passes the current Keeper prerequisite gate.
fn check_prerequisites(snapshot: &Value, keys: &BTreeSet<String>) -> Result<(), String> {
    let prerequisites = selection::Prerequisites::read(snapshot)?;
    for key in keys {
        let row = prerequisites
            .member(key)
            .ok_or_else(|| format!("Keeper snapshot missing {key}"))?;
        let parked = prerequisites.parked(row);
        if !parked.is_empty() {
            return Err(format!(
                "parked roster member: {}",
                serde_json::json!(parked)
            ));
        }
    }
    Ok(())
}

/// Whether a short batch is compared with started items only, as a feeder tick above the bound
/// compares it. The card has no say: the repository's bound of open pull requests must be passed
/// or unknown now, and the Keeper must show work on every member of the roster.
fn only_started(
    env: &Env,
    repo: &Path,
    keeper: &impl Transport,
    keys: &BTreeSet<String>,
) -> Result<bool, String> {
    let policy = runtime::load_policy(&repo.join(POLICY)).ok();
    let Some(bound) = policy.and_then(|policy| policy.open_pr_bound) else {
        return Ok(false);
    };
    if backlog::open_pulls(repo, env).is_ok_and(|open| open <= bound) {
        return Ok(false);
    }
    // Only the snapshot says which claim each evidence row belongs to.
    let snapshot = keeper.call("snapshot?fmt=json", None)?;
    let rows = snapshot["items"]
        .as_array()
        .ok_or("Keeper snapshot missing items")?;
    for key in keys {
        let row = rows
            .iter()
            .find(|row| row["key"].as_str() == Some(key.as_str()))
            .ok_or_else(|| format!("Keeper snapshot missing {key}"))?;
        if !selection::started(&selection::decode_task(&item_facts(keeper, key, row)?)?) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The facts of one item: its row of the snapshot, which holds the state, the claim epoch and the
/// evidence of one instant, with the work on record that only `show` says. `show` gives no epoch
/// per evidence row, so it is taken only while it names the state and epoch of the row.
fn item_facts(keeper: &impl Transport, key: &str, row: &Value) -> Result<Value, String> {
    let shown = keeper.call(&format!("show?fmt=json&key={key}"), None)?;
    if shown["state"] != row["state"] || shown["epoch"] != row["epoch"] {
        return Err(format!("{key} changed while it was read"));
    }
    let mut item = row.clone();
    item["context"] = [
        "work_exists",
        "newer_decisions",
        "superseded_premises",
        "superseded_contract",
    ]
    .iter()
    .map(|name| ((*name).to_owned(), shown[*name].clone()))
    .collect::<serde_json::Map<_, _>>()
    .into();
    Ok(item)
}

/// Read authoritative roster members, then use feeder scope matching on eligible Keeper rows.
/// With `only_started`, an item without work on record is not one the batch left out.
fn related_ready(
    keeper: &impl Transport,
    repo: &Path,
    keys: &BTreeSet<String>,
    only_started: bool,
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
    let mut ready = super::form::ready_for_project(keeper, project)?;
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
    selection::prepare_prerequisites(&mut ready, &snapshot, project)?;
    for row in ready["items"].as_array().expect("validated ready items") {
        selection::decode_task(row)?;
    }
    for item in selection::eligible(&ready, &[]).expect("validated ready response") {
        if !keys.contains(item.key.as_str())
            && (!only_started || selection::started(&item))
            && selection::related(&scope(item)?, &batch)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Validate the spawn card before placement, or verify its incident receipt at registration.
pub fn run(env: &Env, args: &[String]) -> i32 {
    if let Some((flag, rest)) = args.split_first() {
        if flag == "--check-pick" {
            return match runtime::check_owner(env, rest) {
                Ok(()) => 0,
                Err(reason) => {
                    eprintln!("{}", pg_worker_core::redact::redact(&reason));
                    2
                }
            };
        }
    }
    let (recording, args) = match args {
        [flag, rest @ ..] if flag == "--record-owner-incident" => (true, rest),
        _ => (false, args),
    };
    let result: Result<Option<Value>, String> = (|| {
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
        let incident = admit_size(
            &card,
            recording,
            |card| {
                use pg_worker_core::run::chain_record_pick::booking::{self, Booking};
                let home = Path::new(env.get("HOME").ok_or("pick_booking_missing")?);
                Booking::authorize(&booking::state(home), card)?.ok_or("pick_booking_missing")?;
                Ok(())
            },
            |keys| {
                let keeper = Keeper { env };
                only_started(env, repo, &keeper, keys)
                    .and_then(|only| related_ready(&keeper, repo, keys, only))
                    .map_err(|error| {
                        format!("batch_size: cannot verify related ready items: {error}")
                    })
            },
        )?;
        if recording && incident.is_none() {
            return Err("batch_size: missing owner_incident exception".into());
        }
        let snapshot = Keeper { env }.call("snapshot?fmt=json", None)?;
        let keys = roster(&card)?;
        check_prerequisites(&snapshot, &keys)?;
        let receipt = incident
            .map(|incident| incident.verify(env, &snapshot, &keys))
            .transpose()?;
        // Registration already ran the target's lane guard on the final roster.
        if !recording && card["run_kind"] == "native-codex" {
            check_native_duplicate(env, repo, &card)?;
        }
        Ok(receipt)
    })();
    match result {
        Ok(Some(receipt)) => {
            println!("{receipt}");
            0
        }
        Ok(None) => 0,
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

    /// A fix roster still needs verified prerequisite inputs before placement.
    #[test]
    fn roster_classifier_requires_confirmed_owner_input() {
        let card = json!({"item_keys":["demo:A"],"batch_reason":"fix-round:owner-input"});
        assert!(check(&card, |_| unreachable!("fix rounds are size-exempt")).is_ok());
        let keys = roster(&card).unwrap();
        let mut snapshot = json!({"items":[{"key":"demo:A","state":"claimed",
            "prerequisites_reviewed":true,"prerequisites":[
                {"kind":"owner_data","input_id":"measurements","owner":"fixture","resolution":null}]}]});
        let reason = check_prerequisites(&snapshot, &keys).unwrap_err();
        assert!(reason.contains("measurements"), "{reason}");
        snapshot["items"][0]["prerequisites"][0]["resolution"] = json!("confirmed");
        assert!(check_prerequisites(&snapshot, &keys).is_ok());
    }

    /// Aliases for the same item cannot fill an undersized batch.
    #[test]
    fn count_uses_canonical_item_keys() {
        let card = json!({"item_keys":["demo:A","demo:demo:A","demo:B","demo:C","demo:D"]});
        assert_eq!(
            check(&card, |_| unreachable!("no Keeper exception requested")),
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
                check(&card, |keys| related_ready(
                    &keeper,
                    repo.path(),
                    keys,
                    false
                )),
                Err("batch_size: 1 items, 5 to 20 required".into())
            );
        }
        let keeper = KeeperFixture(json!({"items":[]}));
        assert!(check(&card, |keys| related_ready(
            &keeper,
            repo.path(),
            keys,
            false
        ))
        .is_ok());
    }

    #[test]
    fn merged_work_cannot_supply_a_related_ready_item() {
        let repo = tempfile::tempdir().unwrap();
        let keeper = KeeperFixture(json!({"items":[
            {"key":"demo:BATCH-1","merged_on_default":true}
        ]}));
        let keys = BTreeSet::from(["demo:BATCH-0".to_owned()]);
        assert!(!related_ready(&keeper, repo.path(), &keys, false).unwrap());
    }

    /// A booked pick passes the same batch-size and related-ready checks as an ordinary card.
    #[test]
    fn a_booked_pick_still_passes_the_batch_size_checks() {
        let pick = |reason: Option<&str>| {
            let mut card = json!({"item_keys":["demo:BATCH-0"],"feeder_pick_run":"run-fixture"});
            if let Some(reason) = reason {
                card["batch_reason"] = json!(reason);
            }
            card
        };
        let booked = |_: &Value| Ok(());
        let size = Err("batch_size: 1 items, 5 to 20 required".to_string());
        assert_eq!(
            admit_size(&pick(None), false, booked, |_| unreachable!("no reason")),
            size
        );
        assert_eq!(
            admit_size(&pick(Some("no-related-ready-item")), false, booked, |_| Ok(
                true
            )),
            size
        );
        assert!(
            admit_size(&pick(Some("no-related-ready-item")), false, booked, |_| Ok(
                false
            ))
            .is_ok()
        );
        let unbooked = |_: &Value| Err("pick_booking_missing".to_string());
        assert_eq!(
            admit_size(&pick(Some("fix-round:x")), false, unbooked, |_| Ok(false)),
            Err("pick_booking_missing".to_string())
        );
    }

    /// Usage text names the owner-incident recording flag accepted by `run`.
    #[test]
    fn usage_names_record_owner_incident_flag() {
        assert!(USAGE.contains("--record-owner-incident"), "{USAGE}");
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
