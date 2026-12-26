//! Writer-place accounting for readiness, placement and target admission.
pub(crate) use pg_worker_core::hosts::{host_row, trusted_checkout};
use pg_worker_core::{host_profile::HostProfile, run::record::counts_against_writer_cap};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    path::Path,
};

/// Whether a record can still hold a writer place: it is running or waiting and has not ended.
/// The inventory parses only such records in full (`records::read_open_runs`).
pub(crate) fn may_hold_place(row: &Value) -> bool {
    matches!(row["status"].as_str(), Some("running" | "waiting")) && row["ended"].is_null()
}

/// Whether a record is a native writer's. Native writer launch required the implement role before
/// records carried it, so a native-codex record that names no role is one.
pub(crate) fn writer_record(row: &Value) -> bool {
    row["run_kind"] == "native-codex"
        && matches!(
            row["role"].as_str(),
            None | Some("implement" | "writer" | "fix")
        )
}

/// Select locally owned native runs that currently occupy a writer place.
pub(crate) fn live_writer(row: &Value) -> bool {
    may_hold_place(row)
        && writer_record(row)
        && row["writer_place_released"] != true
        && row["origin_receipt"] != true
        && row["overflow_remote"] != true
}

/// The records a writer cap counts, or the refusal that names the one which cannot be read.
fn countable_runs(state: &Path) -> Result<Vec<Value>, String> {
    crate::records::checked_runs(state).map_err(|run| {
        let runs = state.join("runs");
        let unread = if run.starts_with("runs directory") {
            runs
        } else {
            runs.join(run).join("record.json")
        };
        format!(
            "writer cap: cannot count writers, {} cannot be read",
            unread.display()
        )
    })
}

fn project_keys(row: &Value) -> Value {
    let card = &row["card"];
    let repo = card["repo"].as_str().or_else(|| row["repo"].as_str());
    let item = card["item_key"]
        .as_str()
        .or_else(|| card["item"].as_str())
        .or_else(|| row["item_key"].as_str())
        .or_else(|| row["item_keys"][0].as_str());
    json!({
        "repo": repo.map(|path| path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default()),
        "project": item.and_then(|key| key.split_once(':').map(|(project, _)| project)),
    })
}

fn occupancy(runs: &Value) -> Value {
    json!(runs
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| live_writer(row))
        .map(project_keys)
        .collect::<Vec<_>>())
}

fn scope<'a>(profile: &'a Value, keys: &Value) -> Option<&'a str> {
    let limits = profile["project_writer_places"].as_object()?;
    [keys["repo"].as_str(), keys["project"].as_str()]
        .into_iter()
        .flatten()
        .find_map(|key| limits.get_key_value(key).map(|(id, _)| id.as_str()))
}

fn limit(profile: &Value, project: Option<&str>, fleet: &Value) -> Value {
    project.map_or_else(
        || fleet.clone(),
        |name| profile["project_writer_places"][name].clone(),
    )
}

/// Derive the default native writer limit from effective CPU and total RAM in MiB.
fn hardware_writer_places(cores: &Value, total_mb: &Value) -> Option<u64> {
    Some((cores.as_i64()?.max(0) as u64 / 4).min(total_mb.as_i64()?.max(0) as u64 / (6 * 1024)))
}

/// The places that a host's explicit limit, its orchestration duty or else its hardware gives;
/// `None` when neither the profile nor the measurements say.
pub(crate) fn writer_places(profile: &Value, cores: &Value, total_mb: &Value) -> Option<u64> {
    if let Some(limit) = profile.get("writer_places") {
        return Some(limit.as_u64().unwrap_or(0));
    }
    if profile["orchestration_only"] == true {
        return Some(0);
    }
    hardware_writer_places(cores, total_mb)
}

/// The registry row of `name` with the writer places of its profile in the trusted checkout,
/// else in `fallback`; `None` when neither checkout is known.
pub(crate) fn host_profile(
    registry: &Value,
    name: Option<&str>,
    home: &Path,
    fallback: Option<&Path>,
) -> Result<Option<Value>, String> {
    let row = name
        .and_then(|name| host_row(registry, name))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let key = row["id"].as_str().filter(|id| !id.is_empty()).or(name);
    let valid = |key: &&str| {
        key.len() <= 32
            && key.starts_with(|c: char| c.is_ascii_lowercase())
            && key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let Some(key) = key.filter(valid) else {
        return Ok(Some(row));
    };
    let Some(checkout) = trusted_checkout(registry, home).or(fallback.map(Path::to_owned)) else {
        return Ok(None);
    };
    let path = HostProfile::path_in(&checkout, key);
    decision(&json!({"path":path.to_str(),"profile":row}), "profile").map(Some)
}

/// Evaluate a placement request or verify the fields to persist on a new native run.
pub(crate) fn decision(request: &Value, action: &str) -> Result<Value, String> {
    Ok(match action {
        "admission-timeout" => {
            let card = &request["card"];
            // Allow the batch launcher its full Keeper retry window.
            if cfg!(target_os = "linux")
                && card["_launch_claim"] == true
                && card["batch_steps"].is_object()
            {
                json!(660)
            } else {
                json!(60)
            }
        }
        #[cfg(target_os = "linux")]
        "abort-admission" => {
            if let Some(run) = request["card"]["admission_run_id"].as_str() {
                let state = Path::new(request["state"].as_str().ok_or("missing admission state")?);
                let card = &request["card"];
                let keys = pg_worker_core::writer_batch_input::card_keys(card, None)?;
                crate::native_writer_host::abort_batch_launch(
                    state,
                    run,
                    card,
                    &keys,
                    "native worker launch failed",
                )?;
            }
            request["record"].clone()
        }
        #[cfg(not(target_os = "linux"))]
        "abort-admission" => request["record"].clone(),
        "admission-record" => admission_record(request)?,
        "prepare-launch" => prepare_launch(request)?,
        "occupancy" => occupancy(request),
        "places" => json!(writer_places(
            &request["profile"],
            &request["cores"],
            &request["total_mb"]
        )),
        "host-profile" => {
            let home_key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            let home = std::env::var_os(home_key).ok_or("missing home")?;
            host_profile(
                &request["registry"],
                request["name"].as_str(),
                Path::new(&home),
                request["checkout"].as_str().map(Path::new),
            )?
            .ok_or("no checkout holds the host profiles")?
        }
        "writer-places" => json!(hardware_writer_places(
            &request["cores"],
            &request["total_mb"]
        )),
        "duplicate-batch" => {
            let state = crate::state::resolve_state(None, |key| std::env::var_os(key))?;
            match crate::native_batch_admission::check_card(&state, &request["card"]) {
                Ok(()) => json!({"admitted":true}),
                Err(error) => json!({"admitted":false,"error":error.into_error_data().message}),
            }
        }
        "profile" => {
            if !request["profile"].is_object() {
                return Err("native writer registry entry must be an object".into());
            }
            let mut merged = request["profile"].clone();
            let path = Path::new(
                request["path"]
                    .as_str()
                    .ok_or("writer profile path missing")?,
            );
            match std::fs::read_to_string(path) {
                Ok(data) => match HostProfile::parse(&data) {
                    Ok(profile) => {
                        if let Some(limit) = profile.writer_limit() {
                            merged["writer_places"] = json!(limit);
                        }
                        merged["project_writer_places"] = json!(profile.project_writer_places);
                    }
                    Err(_) => {
                        merged["writer_places"] = json!(0);
                        merged["project_writer_places"] = json!({});
                    }
                },
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    merged["writer_places"] = json!(0);
                    merged["project_writer_places"] = json!({});
                }
            }
            merged
        }
        "limit" | "capacity" | "record" => {
            let profile = &request["profile"];
            let project = scope(profile, &project_keys(&request["card"]));
            let places = limit(profile, project, &request["places"]);
            // A cap the spawn request carries bounds this computer's places.
            let cap = request["card"]["writer_cap"].as_u64();
            let capped = cap.map_or_else(
                || places.clone(),
                |cap| json!(places.as_u64().map_or(cap, |places| places.min(cap))),
            );
            match action {
                "limit" => capped,
                "record" => {
                    let card = &request["card"];
                    let mut record =
                        json!({"writer_places":places,"writer_capacity_scope":project});
                    if card.get("batch_exception").is_some() {
                        let receipt = crate::native_batch_admission::owner_incident_receipt(card)?;
                        record["batch_exception"] = receipt["batch_exception"].clone();
                        record["batch_exception_count"] = receipt["batch_exception_count"].clone();
                    }
                    record
                }
                _ => {
                    // One rule, two reads. Admission reads each record in full as it judges it,
                    // so it is exact at that moment: a resume publishes `running` without the
                    // admission lock. The inventory's `read_open_runs` sorts the records out
                    // first, which is fast enough for a display and may miss such a run.
                    // A cap counts every record: one that cannot be read may be a writer's.
                    let records = match request["state"].as_str().map(Path::new) {
                        Some(state) if cap.is_some() => Some(countable_runs(state)?),
                        state => state.map(crate::records::list_runs),
                    };
                    // The native admission holds its lock here, so no writer registers between
                    // this count and the saved record.
                    if let (Some(cap), Some(records)) = (cap, &records) {
                        let all = records
                            .iter()
                            .filter(|row| counts_against_writer_cap(row))
                            .count();
                        if all as u64 >= cap {
                            return Ok(json!([all, capped]));
                        }
                    }
                    let rows = records
                        .map(|records| occupancy(&json!(records)))
                        .or_else(|| request.get("runs").map(occupancy));
                    let observed = rows.as_ref().unwrap_or(&request["occupancy"]);
                    let count = observed
                        .as_array()
                        .map(|rows| {
                            rows.iter()
                                .filter(|keys| scope(profile, keys) == project)
                                .count() as u64
                        })
                        .or_else(|| project.is_none().then(|| observed.as_u64()).flatten());
                    json!([count, places])
                }
            }
        }
        _ => return Err("unknown native writer policy action".into()),
    })
}

/// Write the supervisor's private request using the identity and roster returned by admission.
fn prepare_launch(request: &Value) -> Result<Value, String> {
    use pg_worker_core::run::{
        record::{new_run_id, run_dir},
        record_io::atomic_write_private,
    };

    let state = Path::new(request["state"].as_str().ok_or("missing admission state")?);
    let card = &request["card"];
    let run = card["admission_run_id"]
        .as_str()
        .map_or_else(new_run_id, str::to_owned);
    let directory = run_dir(state, &run).map_err(|error| error.to_string())?;
    let mut record = request["record"].clone();
    let fields = record.as_object_mut().ok_or("missing launch record")?;
    fields.insert("run_id".into(), json!(run));
    fields.insert(
        "item_keys".into(),
        card.get("item_keys").cloned().unwrap_or_else(|| json!([])),
    );
    let mut saved = json!({
        "record": record,
        "card": card,
        "prompt": request["prompt"],
        "record_path": directory.join("record.json"),
    });
    if !request["cargo_build"].is_null() {
        saved["cargo_build"] = request["cargo_build"].clone();
    }
    let data = serde_json::to_vec(&saved).map_err(|error| error.to_string())?;
    atomic_write_private(&directory.join("native-request.json"), &data)
        .map_err(|error| error.to_string())?;
    Ok(saved["record"].take())
}

/// Under the registration lock, return the saved run for an admission that already launched.
#[cfg(target_os = "linux")]
fn admission_record(request: &Value) -> Result<Value, String> {
    use pg_worker_core::run::{
        record::run_dir,
        record_file::{read_json, ReadError},
    };

    let state = Path::new(request["state"].as_str().ok_or("missing admission state")?);
    let Some(id) = crate::native_writer_host::saved_batch_launch(
        state,
        &request["card"],
        request["prompt"].as_str().ok_or("missing batch prompt")?,
    )?
    else {
        return Ok(Value::Null);
    };
    let path = run_dir(state, &id)
        .map_err(|error| error.to_string())?
        .join("record.json");
    match read_json(&path) {
        Ok(record) if record["run_id"] == id => Ok(record),
        Err(ReadError::Missing) => Ok(Value::Null),
        _ => Err("invalid admission run record".into()),
    }
}

/// Platforms without native batch claims have no saved batch registration.
#[cfg(not(target_os = "linux"))]
fn admission_record(_: &Value) -> Result<Value, String> {
    Ok(Value::Null)
}

/// JSON bridge for the Python dispatch boundary.
pub(crate) fn execute(
    action: &[String],
    input: impl Read,
    out: &mut dyn Write,
) -> Result<(), String> {
    let [action] = action else {
        return Err("native-writer-policy requires an action".into());
    };
    let mut bytes = Vec::new();
    input
        .take(64 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 64 * 1024 * 1024 {
        return Err("native writer policy input is too large".into());
    }
    let request: Value =
        serde_json::from_slice(&bytes).map_err(|_| "invalid native writer policy JSON")?;
    writeln!(out, "{}", decision(&request, action)?).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_request_uses_the_admitted_run_and_roster() {
        let state = tempfile::tempdir().unwrap();
        for card in [
            json!({"admission_run_id":"run-claimed", "item_keys":["demo:ONE", "demo:TWO"]}),
            json!({"item_keys":["demo:LEGACY"]}),
        ] {
            let input = json!({
                "state":state.path(), "card":card, "prompt":"work",
                "record":{"item_keys":["demo:OLD"], "status":"running"},
                "cargo_build":{"target":"fixture"},
            });
            let record = decision(&input, "prepare-launch").unwrap();
            let run = record["run_id"].as_str().unwrap();
            if let Some(claimed) = card["admission_run_id"].as_str() {
                assert_eq!(run, claimed);
            } else {
                assert!(pg_worker_core::run::record::valid_run_id(run));
            }
            assert_eq!(record["item_keys"], card["item_keys"]);
            let directory = state.path().join("runs").join(run);
            let saved =
                pg_spawnd::record_file::read_json(&directory.join("native-request.json")).unwrap();
            assert_eq!(saved["record"], record);
            assert_eq!(saved["record_path"], json!(directory.join("record.json")));
            for key in ["card", "prompt", "cargo_build"] {
                assert_eq!(saved[key], input[key]);
            }
        }
    }

    #[test]
    fn writer_places_support_one_writer_per_four_cores_and_six_gib() {
        for (cores, total_mb, expected) in [(31, 36 * 1024 - 1, 5), (32, 96 * 1024, 8), (0, 0, 0)] {
            let request = json!({"cores": cores, "total_mb": total_mb});
            assert_eq!(decision(&request, "writer-places").unwrap(), expected);
        }
        assert_eq!(
            decision(&json!({"profile":{}}), "writer-places").unwrap(),
            Value::Null
        );
    }

    #[test]
    fn an_explicit_limit_or_orchestration_comes_before_the_hardware() {
        for (profile, cores, expected) in [
            (json!({"writer_places":6}), json!(64), json!(6)),
            (
                json!({"writer_places":6,"orchestration_only":true}),
                json!(64),
                json!(6),
            ),
            (json!({"writer_places":-1}), json!(64), json!(0)),
            (json!({"writer_places":null}), json!(64), json!(0)),
            (json!({"writer_places":"6"}), json!(64), json!(0)),
            (json!({"orchestration_only":true}), json!(64), json!(0)),
            (json!({"orchestration_only":1}), json!(64), json!(16)),
            (json!({}), Value::Null, Value::Null),
        ] {
            let request = json!({"profile":profile,"cores":cores,"total_mb":192 * 1024});
            assert_eq!(decision(&request, "places").unwrap(), expected, "{request}");
        }
    }

    #[test]
    fn a_host_profile_is_read_from_the_checkout_of_self_else_the_fallback() {
        let checkout = tempfile::tempdir().unwrap();
        let profiles = checkout.path().join("configuration/hosts");
        std::fs::create_dir_all(&profiles).unwrap();
        std::fs::write(
            profiles.join("box-a.toml"),
            "host = 'box-a'\nwriter_places = 3\n",
        )
        .unwrap();
        let row = json!({"id":"box-a","aliases":["Desk"]});
        let own = json!({"id":"me","aliases":[],"repos":{"plangraph":{"root":"~/"}}});
        let fallback = Some(checkout.path());
        let away = Path::new("/nowhere");
        for (registry, home, fallback) in [
            (
                json!({"self":"me","hosts":[row,own]}),
                checkout.path(),
                None,
            ),
            (json!({"self":"me","hosts":[row]}), away, fallback),
        ] {
            let profile = host_profile(&registry, Some("desk"), home, fallback);
            assert_eq!(profile.unwrap().unwrap()["writer_places"], 3, "{registry}");
        }
        let registry = json!({"hosts":[row]});
        assert_eq!(host_profile(&registry, Some("box-a"), away, None), Ok(None));
        // Without a usable name there is no profile file to read.
        assert_eq!(
            host_profile(&registry, None, away, None),
            Ok(Some(json!({})))
        );
    }

    #[test]
    fn a_native_record_without_a_role_is_a_writer_and_a_review_record_is_not() {
        for (mut row, writer) in [
            (json!({"run_kind":"native-codex"}), true),
            (json!({"run_kind":"native-codex","role":"fix"}), true),
            (json!({"run_kind":"native-codex","role":"review"}), false),
            (json!({"run_kind":"claude"}), false),
        ] {
            assert_eq!(writer_record(&row), writer, "{row}");
            row["status"] = json!("running");
            assert_eq!(live_writer(&row), writer, "{row}");
        }
    }

    #[test]
    fn fleet_excludes_project_writers_and_non_writer_roles() {
        let policy = json!({"project_writer_places":{"standalone":10}});
        let rows = json!([
            {"role":"implement","run_kind":"native-codex","status":"waiting","item_key":"standalone:T"},
            {"role":"implement","run_kind":"native-codex","status":"running","repo":"/fixture/ordinary"},
            {"role":"implement","run_kind":"native-codex","status":"running","repo":"/fixture/ordinary",
             "writer_place_released":true,"capacity_wait":{"phase":"fast-checks","reason":"fast_checks_busy"}},
            {"role":"review","run_kind":"native-codex","status":"running","repo":"/fixture/ordinary"},
            {"role":"research","run_kind":"native-codex","status":"running","repo":"/fixture/ordinary"},
            {"role":"implement","run_kind":"native-codex","status":"running","overflow_remote":true},
        ]);
        let seen = occupancy(&rows);
        for (repo, expectation) in [("ordinary", json!([1, 1])), ("standalone", json!([1, 10]))] {
            for (key, values) in [("occupancy", &seen), ("runs", &rows)] {
                let mut request =
                    json!({"profile":policy,"card":{"repo":format!("/fixture/{repo}")},"places":1});
                request[key] = values.clone();
                assert_eq!(decision(&request, "capacity").unwrap(), expectation);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_hand_writer_registered_after_the_feeders_count_fills_the_cap_at_admission() {
        let state = tempfile::tempdir().unwrap();
        let ask = |action: &str, cap: Option<u64>| {
            let mut card = json!({"repo":"/fixture/ordinary"});
            if let Some(cap) = cap {
                card["writer_cap"] = json!(cap);
            }
            let request = json!({"profile":{}, "card":card, "places":4, "state":state.path()});
            decision(&request, action).unwrap()
        };
        // The feeder counted no writer and asks for one of one.
        assert_eq!(ask("capacity", Some(1)), json!([0, 4]));
        let start = |role: &str| {
            let record = json!({"run_kind":"external-harness", "role":role, "host":"fixture"});
            pg_spawnd::external_run::Registered::start(state.path().to_owned(), record).unwrap()
        };
        let _review = start("review");
        let _hand = start("implement");

        // The native admission refuses on `active >= places`.
        assert_eq!(ask("capacity", Some(1)), json!([1, 1]));
        // Placement asks this first; the same bound makes it queue the start and not retry it.
        assert_eq!(ask("limit", Some(1)), json!(1));
        assert_eq!(ask("capacity", Some(2)), json!([0, 4]));
        assert_eq!(ask("capacity", None), json!([0, 4]));
    }

    /// Admission counts active local writers and ignores records that have no place to hold.
    #[test]
    fn a_queued_or_parked_start_holds_no_place_under_a_cap() {
        let row = |fields: Value| {
            let mut row = json!({"role":"implement", "status":"running"});
            row.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            counts_against_writer_cap(&row)
        };
        assert!(row(json!({})));
        assert!(row(json!({"role":"orchestrate"})));
        assert!(row(json!({"status":"waiting"})));
        for free in [
            json!({"status":"queued"}),
            json!({"status":"completed"}),
            json!({"writer_place_released":true}),
            json!({"status":"stopped", "ended":1.0}),
            json!({"status":"stopped"}),
            json!({"status":"limited", "ended":1.0}),
            json!({"overflow_remote":true}),
            json!({"origin_receipt":true}),
            json!({"role":"research"}),
        ] {
            assert!(!row(free.clone()), "{free}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_cap_counts_nothing_past_a_record_it_cannot_read() {
        let state = tempfile::tempdir().unwrap();
        let run = state
            .path()
            .join("runs/run-00000000000000000000000000000007");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join("record.json"), "{").unwrap();
        let request = |card: Value| {
            json!({"profile":{}, "card":card, "places":4,
            "state":state.path()})
        };

        let refusal = decision(&request(json!({"writer_cap":1})), "capacity").unwrap_err();

        assert!(
            refusal.contains(run.join("record.json").to_str().unwrap()),
            "{refusal}"
        );
        // Without a cap the count stays the best effort it was.
        assert_eq!(
            decision(&request(json!({})), "capacity").unwrap(),
            json!([0, 4])
        );
    }
}
