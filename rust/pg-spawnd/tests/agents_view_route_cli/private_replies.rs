// Private telemetry requests and receipt admission through synthetic SSH peers.

#[test]
fn old_peers_still_answer_without_the_private_option() {
    let answer = json!({"hosts":[{"readable":true,"agents":[],"resources":{}}]});
    let script = format!(
        r#"case "$*" in *wsl.exe*) request=$(cat);; *) request=$*;; esac
case "$request" in
  *--settings-receipts*) touch "$HOME/asked-for-receipts"; printf 'unknown or duplicate flag\n' >&2; exit 2;;
esac
printf '%s' '{answer}'"#
    );
    for (distro, admitted) in [
        (None, true),
        (None, false),
        (Some("Ubuntu"), true),
        (Some("Ubuntu"), false),
    ] {
        let home = tempfile::tempdir().unwrap();
        let entry = json!({"ssh":"far.invalid","spawner_src":"/srv/tree","wsl_distro":distro});
        if admitted {
            let near = json!({"id":"near","aliases":[],"transport":"local","os":"linux",
                "state_dir":"/var/empty","caps":{"max_runs":1,"max_writers":1,
                    "max_seats":1,"max_sessions":1,"mem_floor_mb":512},
                "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":128,"roles":["implement"],"repos":{}});
            let mut far = near.clone();
            far["id"] = "far".into();
            put(
                home.path(),
                ".config/plangraph/hosts.json",
                json!({"version":1,"self":"near","hosts":[near,far]}),
            );
        }
        let (view, _) = collect(home.path(), &script, &entry, &["--write"]);
        assert_eq!(view["hosts"][1]["readable"], true, "{view}");
        assert!(home.path().join("asked-for-receipts").exists());
        let bytes = fs::read(home.path().join(".local/state/plangraph/agents-view.json")).unwrap();
        let stored: Value = serde_json::from_slice(&bytes).unwrap();
        let loads = stored["settings_loads"].as_object().unwrap();
        assert!(loads["$latest_collection"].as_i64().unwrap() > 0);
        assert!(loads
            .keys()
            .all(|host| host == "near" || host == "$latest_collection"));
        if !admitted {
            assert_eq!(loads.len(), 1);
        }
    }
}

/// Controller writes collect private harness pages independently of Settings admission.
#[test]
fn a_registry_outage_keeps_remote_harness_telemetry_private() {
    use pg_worker_core::resource_history::harness;

    let home = tempfile::tempdir().unwrap();
    let id = harness::session_tag("fixture remote session");
    let inventory = json!({"hosts":[{"readable":true,"agents":[],"resources":{}}]});
    let mut private = inventory.clone();
    private["hosts"][0][harness::SOURCE] = json!({"complete":true,"records":[{
        "id":id,"last":100,"role":"implement","model":"fixture-model"
    }]});
    private["settings_loads"] = json!({"far":[{"source":"writer_placement_v1","file":"hosts.json","host":"far","at":100,
        "values":[{"key":["hosts","far","caps","max_runs"],"value":42}]}]});
    let script = format!(
        r#"case "$*" in
  *--settings-receipts*) touch "$HOME/asked-for-private"; printf '%s' '{private}';;
  *) printf '%s' '{inventory}';;
esac"#
    );
    let entry = json!({"ssh":"far.invalid","spawner_src":"/srv/tree"});
    let (public, _) = collect(home.path(), &script, &entry, &[]);
    assert_eq!(public["hosts"][1]["readable"], true);
    assert!(!home.path().join("asked-for-private").exists());
    assert!(public["hosts"][1].get(harness::SOURCE).is_none());

    let (written, _) = collect(home.path(), &script, &entry, &["--write"]);
    assert_eq!(written["hosts"][1]["readable"], true);
    assert!(home.path().join("asked-for-private").exists());
    assert!(written["hosts"][1].get(harness::SOURCE).is_none());
    let inbox = harness::Inbox::load(&home.path().join(harness::INBOX)).unwrap();
    assert!(inbox.hosts["far"].complete);
    assert_eq!(inbox.rows[&id].host, "far");
    assert_eq!(inbox.rows[&id].session.last, Some(100));
    let stored: Value =
        serde_json::from_slice(&fs::read(home.path().join(harness::INVENTORY)).unwrap()).unwrap();
    assert!(stored["hosts"][1].get(harness::SOURCE).is_none());
    assert!(
        stored["settings_loads"]["$latest_collection"]
            .as_i64()
            .unwrap()
            > 0
    );
    assert!(stored["settings_loads"].get("far").is_none());
}
