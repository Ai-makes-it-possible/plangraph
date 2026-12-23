//! Writer admission still runs two Python bodies; the verbs `places` and `host-profile` will
//! replace them, and until then both sides must give the same answer to the same input.
#![cfg(target_os = "linux")]
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

/// Feed both Python functions their cases and print what they return.
const PYTHON: &str = r#"
import json, sys
from plangraph.spawner import overflow
places, profiles = json.load(sys.stdin)
print(json.dumps([[overflow.writer_places(*case) for case in places],
                  [overflow.native_writer_profile(*case) for case in profiles]]))
"#;

/// The JSON that `command` prints for `input`.
fn answer(mut command: Command, input: &Value) -> Value {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Both Python functions of this checkout, calling the command built for this test run.
fn python(home: &Path, places: &[Value], profiles: &[Value]) -> Value {
    let mut command = test_python::command();
    command.args(["-c", PYTHON]).env("HOME", home);
    assert!(test_python::use_cargo_binary(&mut command, "pg-spawnd"));
    answer(command, &json!([places, profiles]))
}

/// One `native-writer-policy` verb of the built command.
fn verb(home: &Path, action: &str, request: Value) -> Value {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    command
        .args(["native-writer-policy", action])
        .env("HOME", home);
    answer(command, &request)
}

#[test]
fn the_places_verb_answers_as_writer_places_does() {
    let (cores, total_mb) = (json!(32), json!(96 * 1024));
    let cases = [
        // profile, cores, total_mb, places
        (json!({"writer_places":6}), &cores, &total_mb, json!(6)),
        (json!({"writer_places":0}), &cores, &total_mb, json!(0)),
        (json!({"writer_places":-1}), &cores, &total_mb, json!(0)),
        (json!({"writer_places":null}), &cores, &total_mb, json!(0)),
        (json!({"writer_places":"6"}), &cores, &total_mb, json!(0)),
        (json!({"writer_places":2.0}), &cores, &total_mb, json!(0)),
        (json!({"writer_places":true}), &cores, &total_mb, json!(0)),
        (
            json!({"orchestration_only":true}),
            &cores,
            &total_mb,
            json!(0),
        ),
        (json!({"orchestration_only":1}), &cores, &total_mb, json!(8)),
        (
            json!({"writer_places":3,"orchestration_only":true}),
            &cores,
            &total_mb,
            json!(3),
        ),
        (json!({}), &cores, &total_mb, json!(8)),
        (json!({}), &Value::Null, &Value::Null, Value::Null),
        (json!({}), &cores, &Value::Null, Value::Null),
        (json!({}), &json!("32"), &total_mb, Value::Null),
        (
            json!({"orchestration_only":true}),
            &Value::Null,
            &Value::Null,
            json!(0),
        ),
    ];
    let home = tempfile::tempdir().unwrap();
    let inputs: Vec<_> = cases
        .iter()
        .map(|(profile, cores, total_mb, _)| json!([profile, cores, total_mb]))
        .collect();
    let answered = python(home.path(), &inputs, &[]);
    for (index, (profile, cores, total_mb, expected)) in cases.iter().enumerate() {
        let request = json!({"profile":profile,"cores":cores,"total_mb":total_mb});
        let rust = verb(home.path(), "places", request.clone());
        assert_eq!(answered[0][index], rust, "{request}");
        assert_eq!(rust, *expected, "{request}");
    }
}

#[test]
fn the_host_profile_verb_answers_as_native_writer_profile_does() {
    let home = tempfile::tempdir().unwrap();
    let profiles = home.path().join("product/configuration/hosts");
    fs::create_dir_all(&profiles).unwrap();
    fs::write(
        profiles.join("box-a.toml"),
        "host = \"box-a\"\nwriter_places = 3\n",
    )
    .unwrap();
    fs::write(profiles.join("box-c.toml"), "not a profile").unwrap();
    let rows = json!([{"id":"box-a","aliases":["Desk"]},
        {"id":"box-b","aliases":[],"writer_places":2},{"id":"box-c","aliases":[]}]);
    let with_self = |own: Value| {
        let mut hosts = rows.as_array().unwrap().clone();
        hosts.push(own);
        json!({"self":"me","hosts":hosts})
    };
    let checkout = with_self(json!({"id":"me","aliases":[],
        "repos":{"plangraph":{"root":"~/product"}}}));
    // Without a checkout of its own `self` leaves the one that runs the code.
    let bare = json!({"self":"me","hosts":[{"id":"me","aliases":[]},
        {"id":"example-host","aliases":["Desk"]}]});
    let nameless = json!({"hosts":rows});
    let cases = [
        (&checkout, json!("box-a")),
        (&checkout, json!("DESK")),
        (&checkout, json!("box-b")),
        (&checkout, json!("box-c")),
        (&checkout, json!("unlisted")),
        (&checkout, json!("Not A Host")),
        (&checkout, Value::Null),
        (&bare, json!("DESK")),
        (&nameless, json!("box-b")),
    ];
    let inputs: Vec<_> = cases
        .iter()
        .map(|(registry, name)| json!([registry, name]))
        .collect();
    let answered = python(home.path(), &[], &inputs);
    let here = test_python::cargo_manifest::manifest_dir();
    let here = here.ancestors().nth(2).unwrap();
    for (index, (registry, name)) in cases.iter().enumerate() {
        let request = json!({"registry":registry,"name":name,"checkout":here});
        let rust = verb(home.path(), "host-profile", request.clone());
        assert_eq!(answered[1][index], rust, "{request}");
    }
    // The answers come from the profile files, not from the registry rows alone.
    assert_eq!(answered[1][1]["writer_places"], 3, "{answered}");
    assert_eq!(answered[1][3]["writer_places"], 0, "{answered}");
    assert!(
        answered[1][7]["project_writer_places"].is_object(),
        "{answered}"
    );
}
