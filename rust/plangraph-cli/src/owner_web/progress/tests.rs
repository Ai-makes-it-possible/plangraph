use super::*;
use crate::feeder::no_progress::{Cause, Reading};

/// Persist one alarm, render it in Now, and remove its markup after progress.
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
    let body =
        String::from_utf8(embed(shell, &alarms, ["Keeper ready items"].into_iter()).unwrap())
            .unwrap();
    assert_eq!(body.matches("data-finding=\"no_progress\"").count(), 1);
    assert!(body.contains("sample&lt;&amp;&gt;"));
    assert!(body.contains("Writer model budgets are used up"));
    assert!(body.contains("Keeper ready items could not be read."));
    assert!(body.contains(r##"a[href="#/now"][aria-current="page"]"##));

    sample.last_commit = Some(3701);
    let alarms = record(&path, 3701, &[sample]).unwrap();
    assert!(embed(shell, &alarms, std::iter::empty()).is_none());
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
