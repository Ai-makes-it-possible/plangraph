use super::*;
use crate::feeder::no_progress::{Cause, Reading};

/// Persist one alarm, publish it for Now, and remove it after progress.
#[test]
fn now_shows_one_project_alarm_until_progress() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("findings.json");
    let mut sample = Reading {
        project: "sample<&>".into(),
        paused: false,
        ready: Some(true),
        writer: false,
        last_commit: None,
        last_close: None,
        cause: Cause::ModelUsedUp,
    };
    let shell = br#"<html><body><div id="root"></div></body></html>"#;
    assert!(record(&path, 100, std::slice::from_ref(&sample))
        .unwrap()
        .is_empty());
    let alarms = record(&path, 3700, std::slice::from_ref(&sample)).unwrap();
    let mut files = BTreeMap::from([("index.html".into(), shell.to_vec())]);
    write_data(
        &mut files,
        &alarms,
        &["Keeper ready items".into()].into(),
        &BTreeSet::new(),
    );
    assert_eq!(files["index.html"], shell);
    let report =
        |files: &BTreeMap<String, Vec<u8>>| serde_json::from_slice::<Value>(&files[FILE]).unwrap();
    assert_eq!(
        report(&files)["findings"],
        json!([
            {"project":"sample<&>", "since":100, "cause":"Writer model budgets are used up"}
        ])
    );
    assert_eq!(report(&files)["sources"], json!(["Keeper ready items"]));

    sample.last_commit = Some(3701);
    let alarms = record(&path, 3701, &[sample]).unwrap();
    write_data(&mut files, &alarms, &BTreeSet::new(), &BTreeSet::new());
    assert_eq!(report(&files)["findings"], json!([]));
    assert_eq!(report(&files)["sources"], json!([]));
}

/// An unread inventory preserves watch history. An explicitly hidden project ends its watch.
#[test]
fn now_distinguishes_hidden_projects_from_an_unread_inventory() {
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("findings.json");
    let now = chrono::Utc::now();
    let sample = Reading {
        project: "sample-project".into(),
        paused: false,
        ready: Some(true),
        writer: false,
        last_commit: None,
        last_close: None,
        cause: Cause::NoSession,
    };
    record(&path, now.timestamp() - 3600, &[sample]).unwrap();
    let saved = std::fs::read(&path).unwrap();
    let plan = json!({"generated":now.to_rfc3339(),"items":[{"project":"sample-project"}]});
    let mut files = BTreeMap::from([("plan.json".into(), serde_json::to_vec(&plan).unwrap())]);
    let env = Env::new();
    publish(&path, &env, &mut files);
    assert_eq!(std::fs::read(&path).unwrap(), saved);

    let groups = json!({"schema":1,"projects":[{"project":"sample-project","hidden":true}]});
    files.insert("groups.json".into(), serde_json::to_vec(&groups).unwrap());
    publish(&path, &env, &mut files);
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state, json!({}));
}
