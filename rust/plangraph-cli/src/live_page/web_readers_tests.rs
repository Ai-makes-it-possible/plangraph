use super::*;
use serde_json::json;

fn item(key: &str, more: Value) -> Value {
    let project = key.split(':').next().unwrap();
    let mut item = json!({"key": key, "project": project, "id": "X", "state": "open",
        "title": format!("title of {key}"), "depends_on": ["demo:A", "kiln:SECRET"],
        "choices": {"options": [{"id": "a", "label": "Yes"}], "refs": ["kiln:SECRET"]},
        "evidence": [{"kind": "test", "at": "2030-01-02T10:00:00Z", "verified": true,
            "ref": {"host": "quiet-host"}}],
        "private_note": "quiet-field"});
    item.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    item
}

fn release() -> Files {
    let plan = json!({"generated": "2030-01-02", "head_seq": 7,
        "items": [item("demo:A", json!({})), item("kiln:SECRET", json!({}))],
        "fleet": {"hosts": [{"host_id": "quiet-host"}]},
        "agents_view": {"quiet": 1}, "decision_text": {"D-1": "quiet-decision"},
        "repositories": {"kiln": "quiet/repo"}});
    let groups = json!({"schema": 1,
        "groups": [{"id": "g", "name": "Shown"}, {"id": "h", "name": "quiet-group"}],
        "phases": [{"project": "demo", "phase": "P", "group": "g"},
            {"project": "kiln", "phase": "P", "group": "h"}],
        "items": [{"key": "demo:A", "phase": "P"}, {"key": "kiln:SECRET", "phase": "P"}],
        "projects": [{"project": "demo", "name": "Demo"}, {"project": "kiln", "name": "quiet-kiln"}]});
    Files::from([
        ("plan.json".into(), plan.to_string().into_bytes()),
        ("groups.json".into(), groups.to_string().into_bytes()),
        ("agents.json".into(), br#"{"quiet": 1}"#.to_vec()),
    ])
}

fn added(settings: &str) -> (Files, Option<&'static str>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("readers.toml");
    std::fs::write(&path, settings).unwrap();
    let mut files = release();
    let fault = add(&path, &mut files);
    (files, fault)
}

#[test]
fn a_reader_has_data_files_of_the_given_projects_only() {
    let (files, fault) = added("owner_login = \"owner\"\n[readers]\nguest = [\"demo\"]\n");
    assert_eq!(fault, None);
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "agents.json",
            "groups.json",
            "plan.json",
            "readers/guest/groups.json",
            "readers/guest/plan.json"
        ]
    );
    assert_eq!(files["plan.json"], release()["plan.json"]);
    let read = |name: &str| serde_json::from_slice::<Value>(&files[name]).unwrap();
    for name in ["readers/guest/plan.json", "readers/guest/groups.json"] {
        let text = read(name).to_string();
        for hidden in ["kiln", "quiet", "SECRET"] {
            assert!(!text.contains(hidden), "{name} holds {hidden}: {text}");
        }
    }
    let plan = read("readers/guest/plan.json");
    assert_eq!(
        (&plan["generated"], &plan["head_seq"]),
        (&json!("2030-01-02"), &json!(7))
    );
    let item = &plan["items"][0];
    assert_eq!(plan["items"].as_array().unwrap().len(), 1);
    assert_eq!(item["title"], "title of demo:A");
    assert_eq!(item["depends_on"], json!(["demo:A"]));
    assert_eq!(
        item["choices"],
        json!({"options": [{"id": "a", "label": "Yes"}]})
    );
    assert_eq!(
        item["evidence"],
        json!([{"kind": "test", "at": "2030-01-02T10:00:00Z", "verified": true}])
    );
    let groups = read("readers/guest/groups.json");
    assert_eq!(groups["schema"], 1);
    assert_eq!(groups["groups"], json!([{"id": "g", "name": "Shown"}]));
    assert_eq!(
        groups["projects"],
        json!([{"project": "demo", "name": "Demo"}])
    );
}

/// The shared shell has neither project and only granted findings enter a reader's files.
#[test]
fn a_release_keeps_other_projects_out_of_a_readers_now_page() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("readers.toml");
    std::fs::write(&path, "[readers]\nguest = [\"demo\"]\n").unwrap();
    let mut files = release();
    let shell = br#"<html><body><div id="root"></div></body></html>"#;
    files.insert("index.html".into(), shell.to_vec());
    let report = json!({"findings": [
        {"project": "demo", "since": 100, "cause": "No writer session"},
        {"project": "kiln", "since": 987654, "cause": "Writer model budgets are used up"}
    ], "unread": [{"project": "kiln", "source": "Git commits"}]});
    files.insert(
        "project-progress.json".into(),
        report.to_string().into_bytes(),
    );
    assert_eq!(add(&path, &mut files), None);
    assert_eq!(files["index.html"], shell);
    let owner: Value = serde_json::from_slice(&files["project-progress.json"]).unwrap();
    assert_eq!(owner["findings"].as_array().unwrap().len(), 2);
    assert_eq!(owner, report);
    let guest: Value =
        serde_json::from_slice(&files["readers/guest/project-progress.json"]).unwrap();
    assert_eq!(guest["findings"], json!([owner["findings"][0].clone()]));
    assert_eq!(guest["unread"], json!([]));
    for (name, bytes) in &files {
        if name.starts_with("readers/guest/") {
            let text = std::str::from_utf8(bytes).unwrap();
            for hidden in ["kiln", "SECRET", "987654", "budgets"] {
                assert!(!text.contains(hidden), "{name}: {text}");
            }
        }
    }
}

#[test]
fn a_file_of_readers_that_cannot_be_used_adds_nothing_and_says_so() {
    for settings in [
        "[readers",
        "[readers]\n\"../x\" = [\"demo\"]\n",
        "[readers]\n\"a/b\" = [\"demo\"]\n",
        "[readers]\nguest = []\n",
        "[readers]\nguest = [\"../x\"]\n",
    ] {
        let (files, fault) = added(settings);
        assert!(
            fault.is_some_and(|fault| fault.starts_with("readers:")),
            "{settings}"
        );
        assert_eq!(files, release(), "{settings}");
    }
    let mut files = release();
    assert!(add(
        std::path::Path::new("/nonexistent/readers.toml"),
        &mut files
    )
    .is_some());
    assert_eq!(files, release());
    // No table is no reader and no fault.
    assert_eq!(added("owner_login = \"owner\"\n"), (release(), None));
}
