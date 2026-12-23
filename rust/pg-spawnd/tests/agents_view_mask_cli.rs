//! No field of what the collector prints, stores or publishes holds a masked name.
#![cfg(target_os = "linux")]
#[path = "agents_view_support/mod.rs"]
mod support;

use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::{fs, path::Path};
use support::{command, finished, put};

const NAME: &str = "private-project";
/// The part of the item key behind the project.
const SUFFIX: &str = "confidential-item";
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

/// A pattern may name the project alone or the whole item key: either way no part of the key
/// is shown, also of a row that another computer or an earlier collection masked in part.
#[test]
fn no_part_of_a_private_item_key_is_in_any_form_of_the_inventory() {
    let project = format!("re:^{NAME}$");
    let key = format!("re:^{NAME}:{SUFFIX}$");
    for (rules, gone) in [
        (vec![&project, &key], vec![NAME, SUFFIX]),
        (vec![&project], vec![NAME, SUFFIX]),
        (vec![&key], vec![SUFFIX]),
    ] {
        let words: String = rules.iter().map(|rule| format!("{rule}\n")).collect();
        for (form, text) in forms(&words) {
            for name in &gone {
                assert!(!text.contains(name), "{words}{form}: {text}");
            }
            let data: Value = serde_json::from_str(&text).unwrap();
            let rows: Vec<_> = data["hosts"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|host| host["agents"].as_array().unwrap())
                .collect();
            let names: Vec<_> = rows.iter().map(|row| &row["name"]).collect();
            let all = [
                "run-local",
                "run-kept",
                "run-held",
                "run-far",
                "run-held",
                "run-far",
                "run-held",
            ];
            assert_eq!(names, all, "{words}{form}");
            for row in rows {
                assert_eq!(row["item"], "[redacted]", "{words}{form}: {row}");
                if gone.contains(&NAME) {
                    assert_ne!(row["project"], NAME, "{words}{form}: {row}");
                }
            }
        }
    }
}

/// What the collector prints, stores and publishes for a local row, a kept row and the rows of
/// a POSIX and a WSL host, all of one item, under the word list `words`.
fn forms(words: &str) -> [(&'static str, String); 3] {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let item = format!("{NAME}:{SUFFIX}");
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
    // A row whose project was masked before it came here.
    let held = json!({"name":"run-held","item":format!("[redacted]:{SUFFIX}"),
        "project":"[redacted]"});
    // A silent host whose kept rows an earlier file holds as they were.
    put(
        path,
        STORED,
        json!({"hosts":[{"host":"here","agents":[]},{"host":"gone","readable":true,
            "collected_at":"2026-01-01T00:00:00Z",
            "agents":[{"name":"run-kept","item":item,"project":NAME},held]}]}),
    );
    let answer = json!({"hosts":[{"readable":true,"resources":{},
        "agents":[{"name":"run-far","item":item,"project":NAME},held]}]});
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
    let printed = view(path, &["--json", "--write"]);
    let stored = fs::read_to_string(path.join(STORED)).unwrap();
    let published = view(path, &["--publish"]);
    [
        ("printed", printed),
        ("stored", stored),
        ("published", published),
    ]
}
