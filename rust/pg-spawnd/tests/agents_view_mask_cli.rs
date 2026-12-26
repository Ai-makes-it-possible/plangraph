//! No field of what the collector prints, stores or publishes holds a masked name.
#![cfg(target_os = "linux")]
#[path = "agents_view_support/mod.rs"]
mod support;

use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::{fs, path::Path};
use support::{command, finished, put};

const PRIVATE: &str = "private-project";
const PUBLIC: &str = "public-project";
/// The part of the item key behind the project.
const SUFFIX: &str = "confidential-item";
const MASK: &str = "[redacted]";
const STORED: &str = ".local/state/plangraph/agents-view.json";

/// Run `agents-view` with `flags` in `home`; returns what it printed.
fn view(home: &Path, flags: &[&str]) -> String {
    let mut run = command(
        home,
        &format!("{}:/usr/bin:/bin", home.join("bin").display()),
    );
    run.arg("agents-view").args(flags);
    let output = finished(run);
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// A rule may name the suffix, the project or the whole item key: no part of the key is shown,
/// and the project stays unless it is private itself. Rows that another computer or an earlier
/// collection has masked keep what was decided for their project.
#[test]
fn a_private_item_is_the_mask_and_only_a_private_project_is_masked_with_it() {
    let suffix = SUFFIX.to_owned();
    let project = format!("re:^{PRIVATE}$");
    let public_key = format!("re:^{PUBLIC}:{SUFFIX}$");
    let private_key = format!("re:^{PRIVATE}:{SUFFIX}$");
    for (rules, of, shown) in [
        (vec![&suffix], PUBLIC, PUBLIC),
        (vec![&project], PRIVATE, MASK),
        (vec![&public_key], PUBLIC, PUBLIC),
        (vec![&project, &private_key], PRIVATE, MASK),
    ] {
        let words: String = rules.iter().map(|rule| format!("{rule}\n")).collect();
        for (form, text) in forms(&words, of) {
            assert!(!text.contains(SUFFIX), "{words}{form}: {text}");
            assert!(!text.contains(PRIVATE), "{words}{form}: {text}");
            let data: Value = serde_json::from_str(&text).unwrap();
            let rows: Vec<_> = data["hosts"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|host| host["agents"].as_array().unwrap())
                .map(|row| json!([row["name"], row["item"], row["project"]]))
                .collect();
            // Its project was masked before the row came here.
            let held = json!(["run-held", MASK, MASK]);
            // Only its item was masked before the row came here.
            let done = json!(["run-done", MASK, PUBLIC]);
            let far = json!(["run-far", MASK, shown]);
            let expected = [
                json!(["run-local", MASK, shown]),
                json!(["run-kept", MASK, shown]),
                held.clone(),
                done.clone(),
                far.clone(),
                held.clone(),
                done.clone(),
                far,
                held,
                done,
            ];
            assert_eq!(rows, expected, "{words}{form}");
        }
    }
}

/// What the collector prints, stores and publishes for a local row, a kept row and the rows of
/// a POSIX and a WSL host, all of one item of `project`, and for rows that are already masked,
/// under the word list `words`.
fn forms(words: &str, project: &str) -> [(&'static str, String); 3] {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let item = format!("{project}:{SUFFIX}");
    put(path, "words.txt", words);
    put(
        path,
        "state/runs/run-local/record.json",
        json!({"run_id":"run-local","status":"running","item":item}),
    );
    put(
        path,
        "overflow.json",
        json!({"hosts":{
            "gone":{"ssh":"gone.invalid","spawner_src":"/srv/tree"},
            "posix":{"ssh":"far.invalid","spawner_src":"/srv/tree"},
            "wsl":{"ssh":"win.invalid","wsl_distro":"Ubuntu","spawner_src":"/srv/tree"}}}),
    );
    let held = json!({"name":"run-held","item":format!("{MASK}:{SUFFIX}"),"project":MASK});
    let done = json!({"name":"run-done","item":MASK,"project":PUBLIC});
    // A silent host whose kept rows an earlier file holds as they were.
    put(
        path,
        STORED,
        json!({"hosts":[{"host":"here","agents":[]},{"host":"gone","readable":true,
            "collected_at":"2026-01-01T00:00:00Z",
            "agents":[{"name":"run-kept","item":item,"project":project},held,done]}]}),
    );
    let answer = json!({"hosts":[{"readable":true,"resources":{},
        "agents":[{"name":"run-far","item":item,"project":project},held,done]}]});
    fs::create_dir(path.join("bin")).unwrap();
    // The host `gone` gives nothing; the others answer.
    write_ready_script(
        &path.join("bin"),
        "ssh",
        &format!(
            "#!/bin/sh\n[ $# -gt 0 ] || exit 0\ncase \"$*\" in *gone.invalid*) exit 255;; esac\n\
             printf '%s' '{answer}'\n"
        ),
    );
    let printed = view(path, &["--json"]);
    let summary = view(path, &["--json", "--write"]);
    assert!(summary.starts_with("agents-view:") && summary.lines().count() == 1);
    assert!(!summary.contains(SUFFIX) && !summary.contains(PRIVATE));
    let stored = fs::read_to_string(path.join(STORED)).unwrap();
    let published = view(path, &["--publish"]);
    [
        ("printed", printed),
        ("stored", stored),
        ("published", published),
    ]
}
