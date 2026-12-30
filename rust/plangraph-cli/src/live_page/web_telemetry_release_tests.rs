use super::*;
use pg_worker_core::resource_history::{self, Frame, DAY, SLOT};
use rusqlite::Connection;
use serde_json::{json, Value};

/// The switched release carries the groups, resource history and telemetry clocks.
#[test]
fn release_preserves_groups_history_and_telemetry_clocks() {
    let site = Fixture::new();
    site.seed();
    fs::remove_file(site.path("private/render-tree/ui/package-lock.json")).unwrap();
    site.write("scrub-words", "");
    site.write("groups.json", r#"{"groups":[],"source_modified_at":0}"#);
    const GROUPS_STAMP: u64 = 1_800_000_000;
    let source_time = std::time::UNIX_EPOCH + Duration::from_secs(GROUPS_STAMP);
    fs::File::open(site.path("groups.json"))
        .unwrap()
        .set_modified(source_time)
        .unwrap();
    let inventory = json!({"hosts":[{"host":"fixture-node","last_contact_at":"observed",
        "resources":{"cores":{"used":2},"memory_gb":{"used":8}}} ]});
    site.write(
        "home/.local/state/plangraph/agents-view.json",
        &inventory.to_string(),
    );
    let now = chrono::Utc::now().timestamp();
    let path = site
        .path("home/.local/state/plangraph")
        .join(resource_history::FILE);
    resource_history::record(&path, Frame::capture(now - 2 * SLOT, &inventory)).unwrap();
    resource_history::record(&path, Frame::capture(now - SLOT, &inventory)).unwrap();
    assert_eq!(site.publish("one"), 0);
    let groups: Value = serde_json::from_str(&site.served("groups.json").unwrap()).unwrap();
    assert_eq!(groups["source_modified_at"], GROUPS_STAMP);
    let history: Value =
        serde_json::from_str(&site.served("resource-history.json").unwrap()).unwrap();
    assert_eq!(history["last_observed_at"], now - SLOT);
    assert_eq!(history["hosts"][0]["host"], "fixture-node");
    let index = ((now - SLOT - history["start"].as_i64().unwrap()) / SLOT) as usize;
    assert_eq!(history["hosts"][0]["cpu"][index], 2.0);
    let telemetry: Value = serde_json::from_str(&site.served("telemetry.json").unwrap()).unwrap();
    let generated = telemetry["generated_at"].as_i64().unwrap();
    assert!((now..=chrono::Utc::now().timestamp()).contains(&generated));
    assert_eq!(
        telemetry["charts"][7]["series"][0]["computer"],
        "fixture-node"
    );
}

/// Collector settings select the repository for hourly, merge and writer data, with a publisher fallback.
#[test]
fn telemetry_reads_the_database_project_and_runs_from_the_collector_environment() {
    let mut site = Fixture::new();
    site.write("scrub-words", "");
    for key in [
        "PLANGRAPH_LANDING_DB",
        "PLANGRAPH_THROUGHPUT_REPO",
        "PLANGRAPH_THROUGHPUT_PROJECT",
        "PLANGRAPH_THROUGHPUT_RUNS",
    ] {
        site.env.insert(key.into(), "stale-render-setting".into());
    }
    let start = chrono::Utc::now().timestamp().div_euclid(DAY) * DAY - DAY;
    let db = Connection::open(site.path("collector db")).unwrap();
    db.execute_batch("CREATE TABLE throughput_hourly(repo TEXT, bucket INTEGER, through INTEGER, items_closed INTEGER);
        CREATE TABLE throughput_landing_membership(repo TEXT, landed_sha TEXT, landed_at INTEGER, digest TEXT, envelope TEXT);
        CREATE TABLE throughput_landing_membership_gap(repo TEXT, landed_sha TEXT, observed_at INTEGER, reason TEXT);
    ").unwrap();
    db.execute(
        "INSERT INTO throughput_hourly VALUES ('fixture/collector', ?1, ?2, 4), ('owner/repo', ?1, ?2, 8)",
        [start, start + 3600],
    )
    .unwrap();
    let landed = start + 1800;
    let heads = [
        "1111111111111111111111111111111111111111",
        "2222222222222222222222222222222222222222",
        "3333333333333333333333333333333333333333",
    ];
    let landed_head = heads[2];
    let pr = 7;
    let round_pr = format!("https://github.com/fixture/collector/pull/{pr}");
    let envelope = json!({"landed_at":landed,"parts":[{"pr":pr,"head":landed_head}]});
    db.execute(
        "INSERT INTO throughput_landing_membership VALUES ('fixture/collector','a',?1,'a',?2)",
        rusqlite::params![landed, envelope.to_string()],
    )
    .unwrap();
    // An incomplete split result can anchor writer attribution, but supplies no whole-head witness.
    site.write(
        "run records/writer/record.json",
        &json!({
            "run_id":"writer","run_kind":"native-codex","role":"implement","final_head":landed_head,
            "review":{"verdict":"ACCEPT","head":landed_head,"seat_group":"fixture-incomplete"},
            "started":start,"review_rounds":3,"round_pr":round_pr,"host":"fixture-node",
        })
        .to_string(),
    );
    site.write("home/.config/plangraph/throughput.env", &format!(
        "PLANGRAPH_LANDING_DB=\"{}\"\nPLANGRAPH_THROUGHPUT_REPO=fixture/collector\nPLANGRAPH_THROUGHPUT_PROJECT=fixture\nPLANGRAPH_THROUGHPUT_RUNS=\"{}\"\n",
        site.path("collector db").display(), site.path("run records").display()));
    site.write(
        "home/.local/state/plangraph/agents-view.json",
        r#"{"hosts":[{"host":"fixture-node"}]}"#,
    );
    let html = format!(r#"{SNAPSHOT}{{"items":[{{"project":"fixture"}}]}}</script>"#);
    let mut scalar_only = Files::new();
    assert!(data(&site.cfg, &site.web(), &html, &mut scalar_only)
        .unwrap()
        .is_empty());
    let telemetry: Value = serde_json::from_slice(&scalar_only["telemetry.json"]).unwrap();
    assert_eq!(telemetry["charts"][4]["series"], json!([]));

    for (index, head) in heads.into_iter().enumerate() {
        let id = format!("review-{index}");
        site.write(
            &format!("run records/{id}/record.json"),
            &json!({
                "run_id":id,"role":"review","status":"completed","exit_code":0,
                "served_family":"claude","head_sha":head,"round_pr":round_pr,
                "ended":start + 300 * (index as i64 + 1),
                "rendered_review_answer":format!("HEAD: {head}\nVERDICT: PASS"),
            })
            .to_string(),
        );
    }
    let mut files = Files::new();
    assert!(data(&site.cfg, &site.web(), &html, &mut files)
        .unwrap()
        .is_empty());
    let output = std::str::from_utf8(&files["telemetry.json"]).unwrap();
    assert!(!output.contains("fixture/collector"));
    assert!(!output.contains("owner/repo"));
    let telemetry: Value = serde_json::from_str(output).unwrap();
    let items = &telemetry["charts"][2]["series"][0];
    assert_eq!(items["project"], "fixture", "{telemetry}");
    assert_eq!(items["values"][0]["value"], 4.0);
    assert_eq!(
        telemetry["charts"][0]["series"][0]["values"][0]["value"],
        1.0
    );
    let rounds = &telemetry["charts"][4]["series"][0];
    assert_eq!(rounds["computer"], "fixture-node", "{telemetry}");
    assert_eq!(rounds["values"][0]["value"], 3.0);

    // An absent collector file or empty repository override uses the default database, project and publisher repository.
    let default_db = site.path("home/.local/share/plangraph/landing-telemetry.sqlite3");
    fs::create_dir_all(default_db.parent().unwrap()).unwrap();
    fs::write(&default_db, fs::read(site.path("collector db")).unwrap()).unwrap();
    let html = format!(r#"{SNAPSHOT}{{"items":[{{"project":"plangraph"}}]}}</script>"#);
    let env_file = "home/.config/plangraph/throughput.env";
    fs::remove_file(site.path(env_file)).unwrap();
    for installed in [false, true] {
        if installed {
            site.write(env_file, "PLANGRAPH_THROUGHPUT_REPO=\n");
        }
        let mut files = Files::new();
        assert!(data(&site.cfg, &site.web(), &html, &mut files)
            .unwrap()
            .is_empty());
        let telemetry: Value = serde_json::from_slice(&files["telemetry.json"]).unwrap();
        assert_eq!(telemetry["charts"][2]["series"][0]["project"], "plangraph");
        assert_eq!(
            telemetry["charts"][2]["series"][0]["values"][0]["value"],
            8.0
        );
    }
}

/// A symlinked collector environment leaves the release usable and explains the missing charts.
#[test]
fn telemetry_reports_an_unreadable_collector_environment() {
    let site = Fixture::new();
    let dir = site.path("home/.config/plangraph");
    fs::create_dir_all(&dir).unwrap();
    site.write("collector-env-target", "");
    symlink(
        site.path("collector-env-target"),
        dir.join("throughput.env"),
    )
    .unwrap();
    let html = format!(r#"{SNAPSHOT}{{"items":[]}}</script>"#);
    let mut files = Files::new();
    assert!(data(&site.cfg, &site.web(), &html, &mut files)
        .unwrap()
        .is_empty());
    let telemetry: Value = serde_json::from_slice(&files["telemetry.json"]).unwrap();
    let charts = telemetry["charts"].as_array().unwrap();
    assert_eq!(charts.len(), 11);
    for chart in &charts[..7] {
        assert_eq!(chart["series"], json!([]));
        assert_eq!(
            chart["missing"],
            "The throughput collector environment could not be read."
        );
    }
}

/// The published file says why the agent readings lack data, by the tree's own age limit.
#[test]
fn telemetry_publishes_old_agent_readings_by_the_configured_age_limit() {
    let site = Fixture::new();
    site.write("scrub-words", "");
    // Readings five minutes old: fresh at the usual quarter hour, old at this tree's one minute.
    site.write(
        "live/configuration/settings-page.toml",
        "schema = 1\nagents_stale_seconds = 60\nsource = []\n",
    );
    let inventory = json!({"hosts":[{"host":"fixture-node","last_contact_at":"observed",
        "resources":{"cores":{"used":2}}} ]});
    site.write(
        "home/.local/state/plangraph/agents-view.json",
        &inventory.to_string(),
    );
    let at = chrono::Utc::now().timestamp() - SLOT;
    let path = site
        .path("home/.local/state/plangraph")
        .join(resource_history::FILE);
    resource_history::record(&path, Frame::capture(at, &inventory)).unwrap();
    let html = format!(r#"{SNAPSHOT}{{"items":[]}}</script>"#);
    let mut files = Files::new();
    data(&site.cfg, &site.web(), &html, &mut files).unwrap();
    let telemetry: Value = serde_json::from_slice(&files["telemetry.json"]).unwrap();
    let day = chrono::DateTime::from_timestamp(at, 0).unwrap();
    let reason = format!("Agent readings: last record of {}.", day.format("%Y-%m-%d"));
    for chart in &telemetry["charts"].as_array().unwrap()[7..] {
        assert_eq!(chart["reason"], json!(reason), "{chart}");
    }
}
