//! A feeder writer starts only with its spec card's write set as files and a lane branch.
use plangraph_cli::feeder::*;
use serde_json::{json, Value};

#[derive(Default)]
struct Fake {
    calls: Vec<String>,
    cards: Vec<Value>,
    briefs: Vec<String>,
}
impl Launch for Fake {
    fn claim(&mut self, key: &str) -> Result<u64, ClaimError> {
        self.calls.push(format!("claim {key}"));
        Ok(3)
    }
    fn start(
        &mut self,
        card: &Value,
        brief: &str,
        _claims: &std::collections::BTreeMap<String, u64>,
    ) -> Result<Value, String> {
        self.cards.push(card.clone());
        self.briefs.push(brief.into());
        Ok(json!({"run_id":"run-ok","status":"running"}))
    }
    fn release(&mut self, key: &str, epoch: u64) -> Result<(), String> {
        self.calls.push(format!("release {key} {epoch}"));
        Ok(())
    }
}

fn facts() -> HostFacts {
    serde_json::from_value(json!({"host":"dell","free_ram_bytes":8000000000u64,
        "free_disk_bytes":20000000000u64,"quota_remaining_percent":80,"observed_at":1000,"now":1001}))
    .unwrap()
}

fn item(key: &str, priority: i64) -> Value {
    json!({"key":key,"title":key,"priority":priority,"state":"open","epoch":0,"files":[]})
}

#[test]
fn only_an_item_with_a_spec_write_set_is_claimed_and_its_card_carries_files_and_a_lane() {
    let repo = tempfile::tempdir().unwrap();
    let specs = repo.path().join("docs/specs");
    std::fs::create_dir_all(&specs).unwrap();
    let write_set = ["rust/a.rs", "rust/a_tests.rs"];
    std::fs::write(
        specs.join("WITH-SPEC.card.yaml"),
        json!({"project":"plangraph","cards":{"WITH-SPEC":{"write_set":write_set}}}).to_string(),
    )
    .unwrap();
    std::fs::write(
        specs.join("EMPTY-SPEC.card.yaml"),
        json!({"project":"plangraph","cards":{"EMPTY-SPEC":{"write_set":[]}}}).to_string(),
    )
    .unwrap();
    let ready = json!({"items":[item("plangraph:NO-SPEC", 9), item("plangraph:EMPTY-SPEC", 8),
        item("plangraph:WITH-SPEC", 1)]});

    let (admitted, skipped) = with_spec_write_sets(&ready, repo.path());
    let reasons: Vec<(&str, &str)> = skipped
        .iter()
        .map(|row| {
            (
                row["item_key"].as_str().unwrap(),
                row["reason"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reasons,
        [
            ("plangraph:NO-SPEC", "no_spec"),
            (
                "plangraph:EMPTY-SPEC",
                "no_spec: spec card names no write_set"
            )
        ]
    );

    let mut fake = Fake::default();
    let row = tick(
        &admitted,
        &[],
        &facts(),
        &Policy::default(),
        "rules",
        "/repo",
        "/reviews",
        false,
        &mut fake,
    );
    assert_eq!(row["item_key"], "plangraph:WITH-SPEC", "{row}");
    assert_eq!(fake.calls, ["claim plangraph:WITH-SPEC"]);
    assert_eq!(fake.cards[0]["files"], json!(write_set));
    assert_eq!(
        fake.cards[0]["push_ref"],
        "refs/heads/lane/feeder-with-spec"
    );
    assert!(fake.briefs[0].contains("Files:\nrust/a.rs\nrust/a_tests.rs"));
    assert!(fake.briefs[0].contains("Lane branch: lane/feeder-with-spec"));
}

#[test]
fn an_incomplete_spec_write_set_is_reported_before_claim() {
    let repo = tempfile::tempdir().unwrap();
    let specs = repo.path().join("docs/specs");
    std::fs::create_dir_all(&specs).unwrap();
    for invalid in [json!(null), json!(""), json!("   ")] {
        std::fs::write(
            specs.join("A.card.yaml"),
            json!({"cards":{"A":{"write_set":["src/a.rs",invalid]}}}).to_string(),
        )
        .unwrap();
        let ready = json!({"items":[item("plangraph:A", 10)]});
        let (admitted, skipped) = with_spec_write_sets(&ready, repo.path());
        assert_eq!(admitted["items"], json!([]));
        assert_eq!(
            skipped[0]["reason"],
            "no_spec: write_set has an invalid file"
        );
    }
}

#[test]
fn feeder_specs_canonicalizes_aliases_and_rejects_parent_components() {
    let repo = tempfile::tempdir().unwrap();
    let specs = repo.path().join("docs/specs");
    std::fs::create_dir_all(&specs).unwrap();
    std::fs::write(
        specs.join("ALIAS.card.yaml"),
        r#"{"cards":{"ALIAS":{"write_set":["src//./shared.rs"]}}}"#,
    )
    .unwrap();
    std::fs::write(
        specs.join("PARENT.card.yaml"),
        r#"{"cards":{"PARENT":{"write_set":["src/sub/../shared.rs"]}}}"#,
    )
    .unwrap();
    let ready = json!({"items":[item("plangraph:PARENT", 9), item("plangraph:ALIAS", 8)]});
    let (admitted, skipped) = with_spec_write_sets(&ready, repo.path());
    assert_eq!(
        skipped,
        [json!({"item_key":"plangraph:PARENT","reason":"no_spec: write_set has an invalid file"})]
    );
    assert_eq!(admitted["items"][0]["files"], json!(["src/shared.rs"]));
    let runs = [Run {
        run_id: "run-active".into(),
        item_key: "plangraph:ACTIVE".into(),
        files: vec!["src/./shared.rs".into()],
        status: "running".into(),
        role: "implement".into(),
        ..Run::default()
    }];
    let mut fake = Fake::default();
    let row = tick(
        &admitted,
        &runs,
        &facts(),
        &Policy::default(),
        "rules",
        "/repo",
        "/reviews",
        false,
        &mut fake,
    );
    assert_eq!(row["decision"], "idle", "{row}");
    assert!(fake.calls.is_empty());
}

#[test]
fn feeder_specs_reports_unreadable_and_invalid_cards_before_claim() {
    let repo = tempfile::tempdir().unwrap();
    let specs = repo.path().join("docs/specs");
    std::fs::create_dir_all(&specs).unwrap();
    let path = specs.join("A.card.yaml");
    let ready = json!({"items":[item("plangraph:A", 10)]});
    for (invalid, reason) in [
        (b"{".as_slice(), "no_spec: spec card is not JSON"),
        (b"\xff".as_slice(), "no_spec: spec card unreadable"),
    ] {
        std::fs::write(&path, invalid).unwrap();
        let (admitted, skipped) = with_spec_write_sets(&ready, repo.path());
        assert_eq!(admitted["items"], json!([]));
        assert_eq!(skipped[0]["item_key"], "plangraph:A");
        assert!(skipped[0]["reason"].as_str().unwrap().starts_with(reason));
    }
}

/// A Keeper whose spec check holds the keys ending in `held`.
struct SpecGate;
impl Transport for SpecGate {
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        assert_eq!(verb, "spec_gate?fmt=json");
        let rows: Vec<Value> = body.unwrap()["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|key| {
                let code = key
                    .as_str()
                    .unwrap()
                    .ends_with("held")
                    .then_some("needs_spec");
                let detail = match key.as_str().unwrap().ends_with("old") {
                    true => "receipt 0123abc",
                    false => "not on main",
                };
                json!({"key":key,"mode":"enforce","code":code,"detail":detail})
            })
            .collect();
        Ok(json!({"items":rows}))
    }
}

/// A launcher behind the production subset rule.
#[derive(Default)]
struct Gated {
    fake: Fake,
    refreshed: Vec<Vec<String>>,
    /// Every roster the gate was asked about, before any claim of it.
    asked: Vec<(Vec<String>, usize)>,
    refuse_claim: Option<&'static str>,
    start_error: Option<(&'static str, bool)>,
}
impl Launch for Gated {
    fn claim(&mut self, key: &str) -> Result<u64, ClaimError> {
        if self.refuse_claim == Some(key) {
            return Err(ClaimError::Refused("spec_stale: moved".into()));
        }
        self.fake.claim(key)
    }
    fn spec_admission(
        &mut self,
        keys: &[String],
        owner_named: bool,
    ) -> Result<plangraph_cli::spec::admission::Selection, String> {
        self.asked.push((keys.to_vec(), self.fake.calls.len()));
        let refreshed = &mut self.refreshed;
        plangraph_cli::spec::admission::select(&SpecGate, keys, owner_named, &mut |due| {
            refreshed.push(due.to_vec());
            Ok(json!({}))
        })
    }
    fn start(
        &mut self,
        card: &Value,
        brief: &str,
        claims: &std::collections::BTreeMap<String, u64>,
    ) -> Result<Value, String> {
        self.fake.start(card, brief, claims)
    }
    fn start_with_ownership(
        &mut self,
        card: &Value,
        brief: &str,
        claims: &std::collections::BTreeMap<String, u64>,
    ) -> Result<Value, (String, bool)> {
        match self.start_error {
            Some((error, uncertain)) => Err((error.into(), uncertain)),
            None => self.start(card, brief, claims).map_err(|e| (e, false)),
        }
    }
    fn release(&mut self, key: &str, epoch: u64) -> Result<(), String> {
        self.fake.release(key, epoch)
    }
}

/// One tick over related items, which share a file and therefore form one batch.
fn gated_tick(keys: &[&str], owner_named: bool, launch: &mut Gated) -> Value {
    let items: Vec<Value> = keys
        .iter()
        .enumerate()
        .map(|(at, key)| {
            let mut row = item(key, 100 - at as i64);
            row["files"] = json!(["src/shared.rs"]);
            row["owner_named"] = json!(owner_named && at == 0);
            row
        })
        .collect();
    tick(
        &json!({"items":items}),
        &[],
        &facts(),
        &Policy::default(),
        "rules",
        "/repo",
        "/reviews",
        false,
        launch,
    )
}

fn claimed(launch: &Gated) -> Vec<&str> {
    launch
        .fake
        .calls
        .iter()
        .filter_map(|call| call.strip_prefix("claim "))
        .collect()
}

#[test]
fn feeder_preserves_spec_refusal_and_releases_unstarted_claims() {
    // Five ready members start past one waiting member after one refresh.
    let keys = ["p:a-1", "p:a-2", "p:a-held", "p:a-3", "p:a-4", "p:a-5"];
    let mut launch = Gated::default();
    let row = gated_tick(&keys, false, &mut launch);
    assert_eq!(
        claimed(&launch),
        ["p:a-1", "p:a-2", "p:a-3", "p:a-4", "p:a-5"],
        "{row}"
    );
    assert_eq!(launch.refreshed, [vec!["p:a-held".to_owned()]]);
    assert_eq!(
        launch.fake.cards[0]["item_keys"],
        json!(["p:a-1", "p:a-2", "p:a-3", "p:a-4", "p:a-5"])
    );
    assert_eq!(launch.fake.cards.len(), 1);
    assert_eq!(
        row["skipped"],
        json!([{"item_key":"p:a-held","reason":"needs_spec: not on main"}])
    );

    // A member admitted on a receipt carries its repair in the writer brief.
    let mut launch = Gated::default();
    gated_tick(&["p:a-old", "p:a-1"], false, &mut launch);
    assert!(launch.fake.briefs[0].contains("plangraph spec repair --ref 0123abc p:a-old"));
    assert!(!launch.fake.briefs[0].contains("repair --ref 0123abc p:a-1"));

    // The owner named the item: the ready subset starts below the floor.
    let mut launch = Gated::default();
    gated_tick(&["p:a-1", "p:a-2", "p:a-held"], true, &mut launch);
    assert_eq!(launch.fake.cards[0]["item_keys"], json!(["p:a-1", "p:a-2"]));

    // Below the floor the ready member returns to ordinary selection; the waiting one stays out.
    let mut launch = Gated::default();
    gated_tick(&["p:a-held", "p:a-1"], false, &mut launch);
    assert_eq!(claimed(&launch), ["p:a-1"]);
    let roster = |keys: &[&str]| -> (Vec<String>, usize) {
        (keys.iter().map(|key| key.to_string()).collect(), 0)
    };
    assert_eq!(
        launch.asked,
        [roster(&["p:a-held", "p:a-1"]), roster(&["p:a-1"])]
    );

    // A refusal at claim or at start leaves no unstarted claim; an uncertain start keeps it.
    let mut launch = Gated {
        refuse_claim: Some("p:a-2"),
        ..Gated::default()
    };
    let row = gated_tick(&["p:a-1", "p:a-2"], false, &mut launch);
    assert_eq!(row["skipped"][0]["reason"], "spec_stale: moved");
    assert_eq!(
        launch.fake.calls,
        ["claim p:a-1", "release p:a-1 3", "claim p:a-1",]
    );
    for uncertain in [false, true] {
        let mut launch = Gated {
            start_error: Some(("needs_spec: p:a-1", uncertain)),
            ..Gated::default()
        };
        let row = gated_tick(&["p:a-1"], false, &mut launch);
        assert!(
            row["reason"].as_str().unwrap().contains("needs_spec"),
            "{row}"
        );
        assert_eq!(
            launch.fake.calls.contains(&"release p:a-1 3".to_owned()),
            !uncertain
        );
    }
}
