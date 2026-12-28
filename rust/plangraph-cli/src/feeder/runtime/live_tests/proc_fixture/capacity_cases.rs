#[test]
fn cpu_pressure_refuses_above_the_limit_and_admits_at_the_limit() {
    let live = Live::new("dell", "[max_writers]\ndell = 5\n");
    fs::create_dir(live.proc("pressure")).unwrap();
    for (pressure, decision) in [(50.0, "would_spawn"), (70.15, "refused")] {
        fs::write(
            live.proc("pressure/cpu"),
            format!(
                "some avg10=1.0 avg60=30.0 avg300={pressure} total=4\nfull avg300=0.0 total=0\n"
            ),
        )
        .unwrap();
        let row = live.decide();
        assert_eq!(row["decision"], decision, "{row}");
        assert_eq!(row["capacity"]["cpu_pressure_avg300"], pressure);
        assert_eq!(row["capacity"]["cpu_pressure_source"], "psi");
        if decision == "refused" {
            assert_eq!(row["reason"], "cpu_pressure avg300=70.15 > 50");
        }
    }
}

/// Fresh Windows memory still caps a larger WSL sample before the usual RAM floor.
#[test]
fn on_wsl_the_windows_free_memory_less_its_floor_caps_the_sample() {
    let mut live = Live::new("dell", "[max_writers]\ndell = 5\n");
    live.env.insert("WSL_INTEROP".into(), "fixture".into());
    fs::write(
        live.proc("version"),
        "Linux version microsoft-standard-WSL2",
    )
    .unwrap();
    let exe = live.dir.path().join("bin/powershell.exe");
    pg_worker_core::executable_test_support::write_executable(
        &exe,
        "#!/bin/sh\nprintf '10000000\\r\\n'\n",
    );
    let row = live.decide();
    let capacity = &row["capacity"];
    assert_eq!(capacity["wsl_free_ram_bytes"], 16_384_000_000u64);
    assert_eq!(capacity["windows_free_ram_bytes"], 10_240_000_000u64);
    assert_eq!(capacity["windows_ram_source"], "live");
    assert_eq!(capacity["free_ram_bytes"], 4_240_000_000u64);
    assert_eq!(row["decision"], "refused");
    assert!(!live.dir.path().join("state").exists());
}

/// Without a Windows reading the normal WSL memory floor still determines admission.
#[test]
fn an_unreadable_windows_side_uses_wsl_memory_and_says_why() {
    let mut live = Live::new("dell", "[max_writers]\ndell = 5\n");
    live.env
        .insert("WSL_INTEROP".into(), "interop-fixture".into());
    let row = live.decide();
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(row["capacity"]["slots_by_ram"], 3);
    assert!(row["notices"][0]
        .as_str()
        .unwrap()
        .starts_with("windows_ram_live_probe: powershell.exe:"));
}

/// The tick carries the observed backlog and stops before proposing a batch.
#[test]
fn landing_backlog_above_policy_refuses_a_shadow_launch() {
    let mut live = Live::new(
        "fixture-worker",
        "landing_backlog_max = 3\n[max_writers]\nfixture-worker = 5\n",
    );
    live.options.landing_backlog = |_, _, limit| backlog::project(limit.unwrap(), Ok(4));
    let row = live.decide();
    assert_eq!(row["decision"], "refused", "{row}");
    assert_eq!(row["reason"], "landing_backlog:4/3");
    assert_eq!(row["limits"]["landing_backlog"]["pending"], 4);
    assert!(row["would_start"].is_null());
}

/// An expired task sample falls back to WSL memory and reports the read failure.
#[test]
fn wsl_uses_the_windows_task_sample_without_powershell() {
    let mut live = Live::new("fixture-worker", "[max_writers]\nfixture-worker = 5\n");
    live.env.insert("WSL_INTEROP".into(), "fixture".into());
    let sample = live.dir.path().join("windows-ram.json");
    live.env.insert(
        "PLANGRAPH_WINDOWS_RAM_SAMPLE".into(),
        sample.to_string_lossy().into_owned(),
    );
    let write_sample = |at| {
        fs::write(
            &sample,
            json!({"at":at,"free_bytes":14_000_000_000u64}).to_string(),
        )
        .unwrap();
    };
    write_sample(TICK);
    let row = live.decide();
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(row["capacity"]["windows_ram_source"], "windows_task");
    for at in [TICK - 301, TICK + 1] {
        write_sample(at);
        let row = live.decide();
        assert_eq!(row["decision"], "would_spawn", "{row}");
        assert!(row["notices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason.as_str().unwrap().contains("windows_ram_unreadable:")));
    }
}

#[test]
fn live_decision_reports_ram_budget_and_psi_pacing() {
    fn permission_denied(_: &Path) -> std::io::Result<fs::File> {
        Err(std::io::ErrorKind::PermissionDenied.into())
    }
    let mut live = Live::new("dell", "[max_writers]\ndell = 5\n");
    fs::write(live.proc("loadavg"), SATURATED).unwrap();
    // (pressure/cpu state, expected pacing): only a missing file paces by load. "not_a_dir"
    // makes the open fail with an error that is not NotFound; "permission_denied" injects
    // that error at the PSI open, whatever the file system or user (root included).
    for (state, paced) in [
        ("missing", true),
        ("valid", false),
        ("malformed", false),
        ("not_a_dir", false),
        ("permission_denied", false),
    ] {
        live.options.open_psi = if state == "permission_denied" {
            permission_denied
        } else {
            capacity::open_psi
        };
        let dir = live.proc("pressure");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_file(&dir);
        match state {
            // The file stays absent for "permission_denied": a real open says NotFound
            // (paced), so only the injected error keeps `load_paced` false.
            "missing" | "permission_denied" => {}
            "not_a_dir" => fs::write(&dir, "").unwrap(),
            _ => {
                fs::create_dir_all(&dir).unwrap();
                let text = if state == "malformed" {
                    "garbage"
                } else {
                    "some avg10=0.00 avg60=0.00 avg300=0.00 total=0\n"
                };
                fs::write(dir.join("cpu"), text).unwrap();
            }
        }
        let row = live.decide();
        let c = &row["capacity"];
        assert_eq!(c["load_paced"], paced, "{state}");
        assert_eq!(c["slots_by_ram"], 3, "{state}");
        assert_eq!(
            c["new_writers_allowed"],
            if paced { 1 } else { 3 },
            "{state}"
        );
        assert_eq!(c["writer_limit"], if paced { 1 } else { 3 }, "{state}");
        assert_eq!(c["free_ram_bytes"], 16_384_000_000u64, "{state}");
        assert_eq!(c["ram_floor_bytes"], 3_000_000_000u64);
        assert_eq!(c["ram_per_writer_bytes"], 4_000_000_000u64);
        assert_eq!(c["load1"], 1_000_000.0);
        assert_eq!(row["decision"], "would_spawn", "{state}: {row}");
    }
}
#[test]
fn live_decision_uses_ram_when_load_is_unavailable() {
    // With a nonbinding policy cap, RAM sets the limit when load is unavailable.
    let live = Live::new("fixture-worker", "[max_writers]\nfixture-worker = 5\n");
    for loadavg in [None, Some("garbage")] {
        if let Some(text) = loadavg {
            fs::write(live.proc("loadavg"), text).unwrap();
        }
        let row = live.decide();
        let c = &row["capacity"];
        assert_eq!(c["load1"], Value::Null);
        assert_eq!(c["load_paced"], false);
        assert_eq!(
            (&c["slots_by_ram"], &c["writer_limit"]),
            (&json!(3), &json!(3))
        );
        assert_eq!(row["decision"], "would_spawn", "{row}");
    }
}
#[test]
fn live_decision_refuses_an_unlisted_host_by_name_with_its_ram_slots() {
    let live = Live::new("mystery", "[max_writers]\ndell = 5\n");
    fs::write(live.proc("loadavg"), "0.1 0.1 0.1 1/2 3\n").unwrap();
    let row = live.decide();
    let c = &row["capacity"];
    assert_eq!(row["reason"], "unknown_host:mystery");
    assert_eq!(c["slots_by_ram"], 3);
    assert_eq!(c["new_writers_allowed"], 0);
    assert_eq!(c["writer_limit"], Value::Null);
}
#[test]
fn facts_file_keeps_the_configured_cap_and_refuses_an_unlisted_host_by_name() {
    let mut live = Live::new("mystery", "[max_writers]\ndell = 5\n");
    live.options.live = false;
    fs::write(
        &live.options.facts,
        json!({"host":"mystery","free_ram_bytes":86_000_000_000u64,
            "free_disk_bytes":20_000_000_000u64,"observed_at":TICK})
        .to_string(),
    )
    .unwrap();
    let row = live.decide();
    assert_eq!(row["reason"], "unknown_host:mystery");
    assert!(row.get("capacity").is_none());
}
/// The tick keeps the name the computer came in with long enough to find its own entry.
#[test]
fn a_tick_takes_the_cap_listed_under_the_name_the_computer_came_in_with() {
    let policy = "[host_aliases]\nfixture-alias = \"fixture-host\"\n\
                  [max_writers]\nfixture-host = 1\nfixture-alias = 2\n";
    let live = Live::new("fixture-alias", policy);
    fs::write(live.proc("loadavg"), "0.1 0.1 0.1 1/2 3\n").unwrap();
    let row = live.decide();
    assert_eq!(row["host"], "fixture-host", "{row}");
    assert_eq!(row["capacity"]["writer_limit"], 2, "{row}");
    assert_eq!(row["slots"], 1, "{row}");
}

/// The policy code that applies the profile ceiling also reports the bytes it loaded.
#[test]
fn settings_loaded_profile_is_the_one_used_for_feeder_capacity() {
    let mut live = Live::new("fixture-worker", "[max_writers]\nfixture-worker = 5\n");
    live.options.record_shadow = true;
    let words = live.dir.path().join("words.txt");
    fs::write(&words, "").unwrap();
    live.env.insert(
        "PLANGRAPH_SCRUB_WORDS".into(),
        words.to_string_lossy().into_owned(),
    );
    let profiles = live.options.repo.join("configuration/hosts");
    fs::create_dir_all(&profiles).unwrap();
    fs::write(
        profiles.join("fixture-worker.toml"),
        "host = 'fixture-worker'\nwriter_places = 2\n",
    )
    .unwrap();

    let row = live.decide();
    let load = &row["settings_loads"][0];
    assert_eq!(load["host"], "fixture-worker");
    assert_eq!(load["file"], "configuration/hosts/example-host.toml");
    assert_eq!(load["at"], TICK);
    assert_eq!(
        load["values"],
        json!([{"key":["writer_places"],"value":"2"}])
    );
    assert_eq!(row["capacity"]["writer_limit"], 2);
}
