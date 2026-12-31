use super::*;

/// An unusable lead card leaves the ordinary proposals intact and the next item is picked.
#[test]
fn trial_selection_checks_a_second_proposal() {
    let feeder = trial_feeder();
    let key = "plangraph:BBB-1";
    let plan = "items: [{id: BBB-1, title: Fixture, evidence_after_deploy: fixture, files: [src/three.rs], checks: [{test: 'cargo target fixture::sample', entry: src/three.rs, result: Sample, command: sample}]}]";
    feeder.write("plan.yaml", plan);
    for suffix in ["md", "card.yaml"] {
        fs::remove_file(feeder.at(&format!("docs/specs/BBB-1.{suffix}"))).unwrap();
    }
    response(
        feeder
            .command()
            .args(["spec", "start", key, ".", "plan.yaml"]),
    );
    land(&feeder);
    let policy = fs::read_to_string(feeder.at("policy.toml")).unwrap();
    feeder.write(
        "policy.toml",
        policy.replace(&format!("{HOST} = 1"), &format!("{HOST} = 2")),
    );
    let now = chrono::Utc::now();
    feeder.write("attempts.json", json!([{"role":"implement", "host":HOST, "exit_class":"ok",
        "started_at":now - chrono::Duration::minutes(2), "ended_at":now - chrono::Duration::minutes(1),
        "item":"plangraph:WORK-1"}]).to_string());
    let next = json!({"key":key,"project":"plangraph","state":"open","priority":10,"epoch":4,
        "updated_at":REVISION,"wish":"WISH-TRIAL-WRITER"});
    for file in ["ready.json", "snapshot.json"] {
        let mut list: Value = serde_json::from_slice(&fs::read(feeder.at(file)).unwrap()).unwrap();
        list["items"].as_array_mut().unwrap().push(next.clone());
        feeder.write(file, list.to_string());
    }
    feeder.write(
        "show-plangraph%3ABBB-1",
        json!({"key":key,"risk_tags":[]}).to_string(),
    );
    fs::remove_file(feeder.at("show-plangraph%3AAAA-1")).unwrap();
    let tick = response(&mut trial(&feeder));
    assert_eq!(
        tick["would_start"][0]["item_key"], "plangraph:AAA-1",
        "{tick}"
    );
    assert_eq!(tick["would_start"][1]["item_key"], key, "{tick}");
    assert_eq!(tick["waiting_pick"]["items"], json!([key]), "{tick}");
    let id = tick["waiting_pick"]["id"].as_str().unwrap();
    let output = feeder
        .command()
        .args(["feed", "start-pick", id])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("usage: plangraph feed --once"));
    assert!(!feeder.at("claims").exists());
    assert!(!feeder.at("spawns").exists());
    assert!(!feeder.at(STATE).join("starts.jsonl").exists());
}
