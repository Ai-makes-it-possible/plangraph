//! A repository renamed upstream is its own failure, with its own alarm.

use super::*;

/// One green run, answered under `repository`.
fn answer(repository: &str) -> Fake {
    let mut row = run_row(TIP, "push", "main", "completed", json!("success"));
    row["repository"] = json!({"full_name": repository});
    row["head_repository"] = json!({"full_name": repository});
    Fake::new(BTreeMap::from([(
        TIP.into(),
        json!({"workflow_runs":[row]}),
    )]))
}

fn prepared(dir: &Path) -> Config {
    let cfg = config(dir);
    fs::write(&cfg.token_file, "GH_TOKEN=fixture").unwrap();
    cfg
}

fn ledger(cfg: &Config) -> Value {
    serde_json::from_slice(&fs::read(&cfg.state).unwrap()).unwrap()
}

#[test]
fn another_repository_name_is_its_own_failure_with_one_alarm() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = prepared(dir.path());
    let fake = answer("owner/renamed");
    for now in [10., 310.] {
        let result = follow(&cfg, &fake, now).unwrap();
        assert_eq!(result["action"], "failed", "{result}");
        assert_eq!(result["reason"], "repository_renamed", "{result}");
        assert_eq!(result["setting"], "owner/repo", "{result}");
        assert_eq!(result["answered"], "owner/renamed", "{result}");
    }
    assert_eq!(*fake.alert_tries.borrow(), 1);
    let renamed = &ledger(&cfg)["repository_renamed"];
    assert_eq!(renamed["setting"], "owner/repo", "{renamed}");
    assert_eq!(renamed["answered"], "owner/renamed", "{renamed}");
    assert!(!fake.counts.borrow().iter().any(|c| c.starts_with("merge ")));
}

#[test]
fn an_undelivered_rename_alarm_is_tried_again_and_a_corrected_setting_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = prepared(dir.path());
    let fake = answer("owner/renamed");
    fake.alert_results.replace(vec![true, false]);
    for now in [10., 310., 610.] {
        follow(&cfg, &fake, now).unwrap();
    }
    assert_eq!(*fake.alert_tries.borrow(), 2);

    let corrected = answer("owner/repo");
    assert_eq!(follow(&cfg, &corrected, 910.).unwrap()["action"], "moved");
    assert_eq!(ledger(&cfg)["repository_renamed"], Value::Null);
    assert_eq!(*corrected.alert_tries.borrow(), 0);
}

#[test]
fn a_rename_seen_at_the_followed_head_is_not_called_not_green() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = prepared(dir.path());
    let mut fake = answer("owner/renamed");
    fake.tip = CURRENT;
    let rows = fake.rows.remove(TIP).unwrap();
    fake.rows.insert(CURRENT.into(), rows);
    assert_eq!(
        follow(&cfg, &fake, 10.).unwrap()["reason"],
        "repository_renamed"
    );
}

#[test]
fn an_answer_under_both_names_does_not_repeat_the_alarm() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = prepared(dir.path());
    let row = |sha: &str, repository: &str, status: &str| {
        let mut row = run_row(sha, "push", "main", status, json!("success"));
        row["repository"] = json!({"full_name": repository});
        row
    };
    // Both names in one answer, then the names split over two commits of one scan.
    let mixed = Fake::new(BTreeMap::from([(
        TIP.into(),
        json!({"workflow_runs":[
            row(TIP, "owner/repo", "completed"), row(TIP, "owner/renamed", "completed")]}),
    )]));
    let split = Fake::new(BTreeMap::from([
        (
            TIP.into(),
            json!({"workflow_runs":[row(TIP, "owner/repo", "in_progress")]}),
        ),
        (
            PARENT.into(),
            json!({"workflow_runs":[row(PARENT, "owner/renamed", "completed")]}),
        ),
    ]));
    for (fake, alarms) in [(&mixed, 1), (&split, 0)] {
        for now in [10., 310.] {
            let result = follow(&cfg, fake, now).unwrap();
            assert_eq!(result["reason"], "repository_renamed", "{result}");
        }
        assert_eq!(*fake.alert_tries.borrow(), alarms);
    }
}
