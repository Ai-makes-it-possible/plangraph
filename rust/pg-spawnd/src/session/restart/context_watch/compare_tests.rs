//! Old against new on one made-up roster. The expected table is what `decide` of the Python
//! watchdog answered for these fixtures.

use super::{
    decide::{decide, Action},
    tests::{row, Fleet, Site},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    time::SystemTime,
};

const CASES: [&str; 8] = [
    "quiet", "waiting", "stuck", "bridge", "lone", "boss", "parked", "watched",
];

const PYTHON: &str = "quiet|none|||
waiting|none|handoff-wait|handoff|ctx 260k, waiting for the session's handoff
stuck|alert|idle-no-marker|hard|ctx 310k, idle 45m after HARD-CAP, no fresh handoff (ready marker missing)
bridge|skip||hard|not a local background session (interactive) at ctx 310k
lone|alert|no-launch-spec|hard|ctx 310k, no launch spec
boss|skip||hard|live children quiet-0001
parked|skip||hard|deliberate stop-role record
watched|skip|attended||attended window active";

/// The session id of a case.
fn id(case: &str) -> &'static str {
    let at = CASES.iter().position(|c| *c == case).unwrap();
    format!("{at:08}-0000-0000-0000-000000000000").leak()
}

/// Old and new decisions on one made-up roster.
#[test]
fn the_port_decides_what_the_python_pass_decided_for_the_same_roster() {
    let site = Site::new();
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    let mut tokens: BTreeMap<&'static str, u64> = CASES.iter().map(|c| (id(c), 310_000)).collect();
    tokens.insert(id("quiet"), 100_000);
    tokens.insert(id("waiting"), 260_000);
    let rows: Vec<Value> = CASES
        .iter()
        .map(|case| {
            let mut row = row(id(case), &format!("{case}-0001"));
            if *case == "bridge" {
                row["kind"] = json!("interactive");
            }
            row
        })
        .collect();
    for case in CASES.iter().filter(|case| **case != "lone") {
        let extra = if *case == "boss" {
            json!({"children": ["quiet-0001"]})
        } else {
            json!({})
        };
        site.spec(case, extra);
    }
    let warning = json!({"level": "hard", "ts": now - 2400.0}).to_string();
    fs::write(site.guard().join(format!("{}.json", id("stuck"))), warning).unwrap();
    let lease = json!({"until": now + 600.0}).to_string();
    let attended = format!("{}.attended.json", id("watched"));
    fs::write(site.guard().join(attended), lease).unwrap();
    fs::create_dir_all(site.state().join("stopped-roles")).unwrap();
    fs::write(site.state().join("stopped-roles/parked.json"), "{}").unwrap();
    let fleet = Fleet {
        tokens,
        idle: BTreeMap::from([(id("stuck"), 2700.0)]),
        clock: now + 1.0,
        ..Fleet::default()
    };
    let watch = site.watch();
    let names: BTreeSet<String> = CASES.iter().map(|c| (*c).to_owned()).collect();
    let root = site.dir.path().to_str().unwrap();
    let decided: Vec<String> = CASES
        .iter()
        .zip(&rows)
        .map(|(case, row)| {
            let d = decide(&fleet, &watch, row, &names);
            let action = match d.action {
                Action::Nothing => "none",
                Action::Skip => "skip",
                Action::Alert => "alert",
                Action::Recycle => "recycle",
            };
            let why = d.why.replace(root, "ROOT");
            format!("{case}|{action}|{}|{}|{why}", d.reason, d.level)
        })
        .collect();
    assert_eq!(decided.join("\n"), PYTHON);
}
