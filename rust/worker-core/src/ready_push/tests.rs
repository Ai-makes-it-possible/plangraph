use super::*;
use crate::fleet_collect::readiness;
use serde_json::json;
use std::{fs, path::PathBuf, process::Command};

fn entry(id: &str, roles: &str) -> serde_json::Value {
    json!({"id":id,"aliases":[],"state_dir":"/tmp","os":"linux","transport":"local","roles":["implement"],
        "env":{"PG_HOST_ROLES":roles},
        "warmup":{"warmup_s":1,"ramp_mb":{"implement":4096}},
        "caps":{"max_runs":4,"max_writers":4,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
        "session_mb":4096,"repos":{}})
}

fn registry() -> HostRegistry {
    HostRegistry::from_json_str(
        &json!({"version":1,"self":"keep","hosts":[
            entry("keep", "keeper,worker"), entry("alpha", "worker"), entry("beta", "worker")
        ]})
        .to_string(),
    )
    .unwrap()
}

fn report(host: &str, at: chrono::DateTime<chrono::Utc>) -> Vec<u8> {
    json!({"host":host,"ok":true,"checked_at":at.to_rfc3339(),"sandbox_ok":true,
        "disk_free_gb":300})
    .to_string()
    .into_bytes()
}

fn ready_dir(home: &Path) -> PathBuf {
    home.join(".local/state/plangraph/host-ready")
}

/// Run the real remote step in a shell with the worker's home.
fn local_put(home: PathBuf) -> impl Fn(&HostEntry, &[(String, Vec<u8>)]) -> io::Result<()> {
    move |_, part| {
        let status = Command::new("sh")
            .arg("-c")
            .arg(remote_script(part))
            .env("HOME", &home)
            .status()?;
        status
            .success()
            .then_some(())
            .ok_or_else(|| io::Error::other("sh failed"))
    }
}

#[test]
fn worker_without_or_with_an_old_reading_gets_the_fresh_one_unchanged() {
    let registry = registry();
    let keeper = tempfile::tempdir().unwrap();
    let dir = ready_dir(keeper.path());
    fs::create_dir_all(&dir).unwrap();
    let now = chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp(), 0).unwrap();
    let fresh = now - chrono::TimeDelta::seconds(40);
    for id in ["keep", "alpha", "beta"] {
        fs::write(dir.join(format!("{id}.json")), report(id, fresh)).unwrap();
    }
    let alpha = tempfile::tempdir().unwrap();
    let old = now - chrono::TimeDelta::seconds(217_900);
    fs::create_dir_all(ready_dir(alpha.path())).unwrap();
    fs::write(
        ready_dir(alpha.path()).join("alpha.json"),
        report("alpha", old),
    )
    .unwrap();
    let alpha_host = registry.resolve("alpha").unwrap();
    assert!(
        readiness(alpha.path(), &registry, alpha_host).is_err(),
        "an old local reading is refused before the hand-over"
    );
    let beta = tempfile::tempdir().unwrap();
    assert!(readiness(beta.path(), &registry, registry.resolve("beta").unwrap()).is_err());

    let outcomes = push(&dir, &registry, |host, part| match host.id.as_str() {
        "alpha" => local_put(alpha.path().into())(host, part),
        _ => local_put(beta.path().into())(host, part),
    });
    assert_eq!(
        outcomes
            .iter()
            .map(|(h, r)| (h.as_str(), r.as_ref().ok().copied()))
            .collect::<Vec<_>>(),
        [("alpha", Some(3)), ("beta", Some(3))]
    );
    for (home, id) in [(alpha.path(), "alpha"), (beta.path(), "beta")] {
        let ready = readiness(home, &registry, registry.resolve(id).unwrap()).unwrap();
        assert_eq!(
            ready.reading.capabilities.checked_at,
            fresh.timestamp() as u64
        );
        let names: Vec<_> = fs::read_dir(ready_dir(home))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert!(
            names.iter().all(|name| !name.ends_with(".tmp")),
            "{names:?}"
        );
        assert_eq!(names.len(), 3, "{names:?}");
    }
}

#[test]
fn an_unreachable_host_does_not_stop_the_others() {
    let registry = registry();
    let keeper = tempfile::tempdir().unwrap();
    let dir = ready_dir(keeper.path());
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("alpha.json"), report("alpha", chrono::Utc::now())).unwrap();
    let beta = tempfile::tempdir().unwrap();
    let outcomes = push(&dir, &registry, |host, part| {
        if host.id == "alpha" {
            Err(io::Error::other("connection refused"))
        } else {
            local_put(beta.path().into())(host, part)
        }
    });
    assert_eq!(outcomes[0].0, "alpha");
    assert_eq!(
        outcomes[0].1.as_ref().unwrap_err().to_string(),
        "connection refused"
    );
    assert_eq!(outcomes[1].1.as_ref().ok(), Some(&1));
    assert!(ready_dir(beta.path()).join("alpha.json").exists());
}

#[test]
fn a_sweep_without_any_report_hands_over_nothing() {
    let keeper = tempfile::tempdir().unwrap();
    let outcomes = push(keeper.path(), &registry(), |_, _| panic!("nothing to put"));
    assert!(outcomes.iter().all(|(_, result)| result.is_err()));
}

#[test]
fn the_remote_step_has_no_double_quote_for_a_wsl_command_line() {
    let script = remote_script(&[("alpha.json".into(), b"{\"a\":\"it's\"}".to_vec())]);
    assert!(!script.contains('"') && !script.contains('\''), "{script}");
    assert!(script.contains("mv -f $d/.alpha.json.tmp $d/alpha.json"));
}

fn wsl_registry() -> HostRegistry {
    let mut wsl = entry("alpha", "worker");
    wsl["wsl_distro"] = json!("Ubuntu");
    wsl["transport"] = json!("ssh");
    wsl["ssh_target"] = json!("winbox");
    let mut plain = entry("beta", "worker");
    plain["ssh_target"] = json!("betabox");
    HostRegistry::from_json_str(
        &json!({"version":1,"self":"keep","hosts":[entry("keep", "keeper,worker"), wsl, plain]})
            .to_string(),
    )
    .unwrap()
}

#[test]
fn a_wsl_host_gets_one_report_per_call_and_others_get_all_in_one() {
    let registry = wsl_registry();
    let keeper = tempfile::tempdir().unwrap();
    let dir = ready_dir(keeper.path());
    fs::create_dir_all(&dir).unwrap();
    for id in ["keep", "alpha", "beta"] {
        fs::write(
            dir.join(format!("{id}.json")),
            report(id, chrono::Utc::now()),
        )
        .unwrap();
    }
    let calls = std::sync::Mutex::new(Vec::new());
    let outcomes = push(&dir, &registry, |host, part| {
        calls.lock().unwrap().push((host.id.clone(), part.len()));
        Ok(())
    });
    assert!(outcomes.iter().all(|(_, r)| *r.as_ref().unwrap() == 3));
    assert_eq!(
        calls.into_inner().unwrap(),
        [
            ("alpha".into(), 1),
            ("alpha".into(), 1),
            ("alpha".into(), 1),
            ("beta".into(), 3)
        ]
    );
}

#[test]
fn the_put_command_goes_through_the_registry_route_and_wraps_the_script_for_wsl() {
    let registry = wsl_registry();
    let part = [("alpha.json".to_string(), b"{}".to_vec())];
    let args = |id: &str| -> Vec<String> {
        let command = put_command(registry.resolve(id).unwrap(), &part).unwrap();
        command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    };
    let script = remote_script(&part);
    let plain = args("beta");
    assert!(plain.contains(&"betabox".to_string()), "{plain:?}");
    assert_eq!(plain.last(), Some(&script));
    let wsl = args("alpha");
    assert!(
        wsl.contains(&"winbox".to_string()) && wsl.contains(&"Ubuntu".to_string()),
        "{wsl:?}"
    );
    assert_eq!(wsl.last(), Some(&format!("\"{script}\"")));
    let mut none = entry("gamma", "worker");
    none["transport"] = json!("local");
    let none = HostRegistry::from_json_str(
        &json!({"version":1,"self":"gamma","hosts":[none]}).to_string(),
    )
    .unwrap();
    assert!(put_command(none.resolve("gamma").unwrap(), &part).is_err());
}

#[test]
fn a_report_that_is_not_an_object_is_left_out_and_never_panics_the_alias_copy() {
    let mut aliased = entry("alpha", "worker");
    aliased["aliases"] = json!(["al"]);
    let registry = HostRegistry::from_json_str(
        &json!({"version":1,"self":"keep","hosts":[entry("keep", "keeper,worker"), aliased,
            entry("beta", "worker")]})
        .to_string(),
    )
    .unwrap();
    let keeper = tempfile::tempdir().unwrap();
    let dir = ready_dir(keeper.path());
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("alpha.json"), b"null").unwrap();
    fs::write(dir.join("beta.json"), report("beta", chrono::Utc::now())).unwrap();
    let outcomes = push(&dir, &registry, |_, _| Ok(()));
    assert_eq!(outcomes[0].1.as_ref().ok(), Some(&1));
    assert_eq!(outcomes[1].1.as_ref().ok(), Some(&1));
}

#[test]
fn a_worker_that_knows_itself_by_an_alias_gets_its_report_under_that_name() {
    let mut aliased = entry("alpha", "worker");
    aliased["aliases"] = json!(["al"]);
    let registry = HostRegistry::from_json_str(
        &json!({"version":1,"self":"keep","hosts":[
            entry("keep", "keeper,worker"),
            aliased
        ]})
        .to_string(),
    )
    .unwrap();
    let keeper = tempfile::tempdir().unwrap();
    let dir = ready_dir(keeper.path());
    fs::create_dir_all(&dir).unwrap();
    let fresh = chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp() - 30, 0).unwrap();
    for id in ["keep", "alpha"] {
        fs::write(dir.join(format!("{id}.json")), report(id, fresh)).unwrap();
    }
    // The worker's own registry lists only itself, under the alias.
    let own = HostRegistry::from_json_str(
        &json!({"version":1,"self":"al","hosts":[entry("al", "worker")]}).to_string(),
    )
    .unwrap();
    let worker = tempfile::tempdir().unwrap();
    let outcomes = push(&dir, &registry, local_put(worker.path().into()));
    assert_eq!(outcomes[0].1.as_ref().ok(), Some(&3));
    let ready = readiness(worker.path(), &own, own.resolve("al").unwrap()).unwrap();
    assert_eq!(
        ready.reading.capabilities.checked_at,
        fresh.timestamp() as u64
    );
}
