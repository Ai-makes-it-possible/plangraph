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

const CASES: [&str; 15] = [
    "ready", "quiet", "waiting", "stuck", "bridge", "lone", "boss", "stale", "nocard", "longcard",
    "edited", "routing", "parked", "watched", "small",
];

const PYTHON: &str = "ready|recycle||hard|ctx 310k, ready marker + fresh handoff/card
quiet|none|||
waiting|none|handoff-wait|handoff|ctx 260k, waiting for the session's handoff
stuck|alert|idle-no-marker|hard|ctx 310k, idle 45m after HARD-CAP, no fresh handoff (ready marker missing)
bridge|skip||hard|not a local background session (interactive) at ctx 310k
lone|alert|no-launch-spec|hard|ctx 310k, no launch spec
boss|skip||hard|live children quiet-0001
stale|alert|pair-problem|hard|ready marker older than launch (ignored)
nocard|alert|pair-problem|hard|no card (ROOT/00000008-0000-0000-0000-000000000000-handoff.card.md)
longcard|alert|pair-problem|hard|card has 41 lines > 40 (ROOT/00000009-0000-0000-0000-000000000000-handoff.card.md)
edited|alert|pair-problem|hard|edited after ready: rerun ready
routing|recycle||hard|router ctx 310k, ready marker + fresh handoff/card
parked|skip||hard|deliberate stop-role record
watched|skip|attended||attended window active
small|recycle|||ctx 5k, ready marker + fresh handoff/card";

/// The session id of a case.
fn id(case: &str) -> &'static str {
    let at = CASES.iter().position(|c| *c == case).unwrap();
    format!("{at:08}-0000-0000-0000-000000000000").leak()
}

/// The ready marker of `case` with its handoff and, unless `card_lines` is 0, its card.
fn marker(site: &Site, case: &str, ts: f64, card_lines: usize, sha: Option<&str>) {
    let sid = id(case);
    let handoff = site.dir.path().join(format!("{sid}-handoff.md"));
    fs::write(&handoff, "# handoff\n").unwrap();
    if card_lines > 0 {
        let card = handoff.with_extension("card.md");
        fs::write(card, "# card\n".repeat(card_lines)).unwrap();
    }
    let mut doc = json!({"session_id": sid, "handoff": handoff, "cwd": site.dir.path(), "ts": ts});
    if let Some(sha) = sha {
        doc["handoff_sha256"] = json!(sha);
    }
    fs::write(
        site.guard().join(format!("{sid}.ready.json")),
        doc.to_string(),
    )
    .unwrap();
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
    tokens.insert(id("small"), 5_000);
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
    marker(&site, "ready", 2000.0, 1, None);
    marker(&site, "stale", 0.5, 1, None);
    marker(&site, "nocard", 2000.0, 0, None);
    marker(&site, "longcard", 2000.0, 41, None);
    marker(&site, "edited", 2000.0, 1, Some(&"0".repeat(64)));
    marker(&site, "routing", 2000.0, 0, None);
    marker(&site, "small", 2000.0, 1, None);
    // The router's marker names no card: the lowest number wins, not the first name in order.
    let status = site.dir.path().join("router/status");
    fs::create_dir_all(&status).unwrap();
    fs::write(status.join("routing-2.card.md"), "# card\n").unwrap();
    fs::write(status.join("routing-10.card.md"), "").unwrap();
    let warning = json!({"level": "hard", "ts": now - 2400.0}).to_string();
    fs::write(site.guard().join(format!("{}.json", id("stuck"))), warning).unwrap();
    let lease = json!({"until": now + 600.0}).to_string();
    let attended = format!("{}.attended.json", id("watched"));
    fs::write(site.guard().join(attended), lease).unwrap();
    fs::create_dir_all(site.ctx.state.join("stopped-roles")).unwrap();
    fs::write(site.ctx.state.join("stopped-roles/parked.json"), "{}").unwrap();
    let fleet = Fleet {
        tokens,
        idle: BTreeMap::from([(id("stuck"), 2700.0)]),
        clock: std::cell::RefCell::new(now + 1.0),
        ..Fleet::default()
    };
    let watch = site.watch(&[]);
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
