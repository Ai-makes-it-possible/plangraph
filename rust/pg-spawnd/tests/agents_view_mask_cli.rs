//! No field of what the collector prints, stores or publishes holds a masked name.
#![cfg(target_os = "linux")]
#[path = "agents_view_support/mod.rs"]
mod support;

use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::{fs, path::Path};
use support::{command, finished, put};

const NAME: &str = "private-project";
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

/// The word list names the project by a pattern that does not match the whole item key.
#[test]
fn a_private_project_stays_masked_in_every_field_of_local_and_remote_rows() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let item = format!("{NAME}:ITEM");
    put(path, "words.txt", format!("re:^{NAME}$\n"));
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
    // A silent host whose kept rows an earlier file holds as they were.
    put(
        path,
        STORED,
        json!({"hosts":[{"host":"here","agents":[]},{"host":"gone","readable":true,
            "collected_at":"2026-01-01T00:00:00Z",
            "agents":[{"name":"run-kept","item":item,"project":NAME}]}]}),
    );
    let answer = json!({"hosts":[{"readable":true,"resources":{},
        "agents":[{"name":"run-far","item":item,"project":NAME}]}]});
    fs::create_dir(path.join("bin")).unwrap();
    // The host `gone` gives nothing; the others answer with rows they have not masked.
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
    for (form, text) in [
        ("printed", &printed),
        ("stored", &stored),
        ("published", &published),
    ] {
        assert!(!text.contains(NAME), "{form}: {text}");
        let data: Value = serde_json::from_str(text).unwrap();
        let rows: Vec<_> = data["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|host| host["agents"].as_array().unwrap())
            .collect();
        let names: Vec<_> = rows.iter().map(|row| &row["name"]).collect();
        assert_eq!(
            names,
            ["run-local", "run-kept", "run-far", "run-far"],
            "{form}"
        );
        for row in rows {
            assert_eq!(row["item"], "[redacted]:ITEM", "{form}: {row}");
            assert_eq!(row["project"], "[redacted]", "{form}: {row}");
        }
    }
}
