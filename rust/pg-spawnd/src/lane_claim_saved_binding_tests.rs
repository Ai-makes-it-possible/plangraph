use super::*;
use std::sync::Mutex;

const KEY: &str = "demo:SAVED";
const RUN: &str = "run-saved";
const FOREIGN: &str = "run-other";
const EXPIRED: &str = "2000-01-01T00:00:00Z";
const LIVE: &str = "2099-01-01T00:00:00Z";

/// A live Show row with the binding omitted for a legacy claim.
fn claimed(key: &str, binding: Option<Value>) -> Value {
    let mut row = json!({"key":key,"state":"claimed","epoch":7,
        "claimed_by":"fixture-holder","lease_until":LIVE});
    if let Some(binding) = binding {
        row["claim_run_id"] = binding;
    }
    row
}

/// Save epochs in the production receipt and record all Keeper requests in order.
struct Fixture {
    dir: tempfile::TempDir,
    call: Call,
    calls: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    /// Seed a saved receipt and one Show reply per key.
    fn new(saved: &Value, shows: BTreeMap<&'static str, Value>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE), saved.to_string()).unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let log = calls.clone();
        let call = Arc::new(move |verb: Verb<'_>| {
            let (request, answer) = match verb {
                Verb::Show(key) => (format!("show {key}"), shows[key].clone()),
                Verb::Claim(key) => (format!("claim {key}"), json!({"epoch":8})),
                Verb::Release(key, epoch) => (format!("release {key} {epoch}"), json!({})),
            };
            log.lock().unwrap().push(request);
            Ok(answer)
        });
        Self { dir, call, calls }
    }

    /// Admit through the supervisor's claim entry point with an optional run identity.
    fn admit(&self, card: &Value, run: Option<&str>) -> Result<Claims, String> {
        let mut record = json!({});
        if let Some(run) = run {
            record["run_id"] = json!(run);
        }
        for_run(
            Some(self.call.clone()),
            self.dir.path(),
            card,
            &mut record,
            BTreeMap::new(),
        )
    }

    /// Check the ordered wire intents, including any rollback.
    fn assert_calls(&self, expected: &[&str]) {
        assert_eq!(self.calls.lock().unwrap().as_slice(), expected);
    }

    /// Read back the saved epoch map.
    fn saved(&self) -> Value {
        read_json(&self.dir.path().join(FILE)).unwrap()
    }
}

/// A foreign run cannot use a matching saved epoch, even with an override.
#[test]
fn a_foreign_bound_saved_epoch_refuses_before_reuse() {
    let saved = json!({KEY:7});
    let fixture = Fixture::new(
        &saved,
        BTreeMap::from([(KEY, claimed(KEY, Some(json!(FOREIGN))))]),
    );
    let card = json!({"lane_admitted":true,"item_keys":[KEY],"lane_override_reason":"fixture"});
    let refusal = fixture.admit(&card, Some(RUN)).unwrap_err();
    assert!(
        refusal.starts_with("keeper_claim_unknown: demo:SAVED: claim run binding"),
        "{refusal}"
    );
    fixture.assert_calls(&["show demo:SAVED"]);
    assert_eq!(fixture.saved(), saved);
}

/// Binding errors and unusable bound epochs never fall through to the ordinary claim.
#[test]
fn unusable_saved_bindings_refuse_without_mutating_the_key() {
    let cases = [
        ("ambiguous", Some(RUN), json!({"claim_run_id":null})),
        ("non-string", Some(RUN), json!({"claim_run_id":[RUN]})),
        (
            "invalid binding",
            Some("bad"),
            json!({"claim_run_id":"bad"}),
        ),
        ("no run", None, json!({})),
        ("invalid run", Some("bad"), json!({})),
        (
            "foreign lapsed",
            Some(RUN),
            json!({"claim_run_id":FOREIGN,"lease_until":EXPIRED}),
        ),
        (
            "foreign newer",
            Some(RUN),
            json!({"claim_run_id":FOREIGN,"epoch":8}),
        ),
        ("matching lapsed", Some(RUN), json!({"lease_until":EXPIRED})),
        ("unreadable lease", Some(RUN), json!({"lease_until":null})),
        (
            "matching in review",
            Some(RUN),
            json!({"state":"in_review","lease_until":null}),
        ),
        (
            "unexpected open binding",
            Some(RUN),
            json!({"state":"open","lease_until":null}),
        ),
        ("different epoch", Some(RUN), json!({"epoch":8})),
        ("invalid epoch", Some(RUN), json!({"epoch":"7"})),
    ];
    let saved = json!({KEY:7});
    let card = json!({"lane_admitted":true,"item_keys":[KEY],"lane_override_reason":"fixture"});
    for (case, run, fields) in cases {
        let mut show = claimed(KEY, Some(json!(RUN)));
        show.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let fixture = Fixture::new(&saved, BTreeMap::from([(KEY, show)]));
        let err = fixture.admit(&card, run).expect_err(case);
        assert!(
            err.starts_with("keeper_claim_unknown: demo:SAVED:"),
            "{case}: {err}"
        );
        fixture.assert_calls(&["show demo:SAVED"]);
        assert_eq!(fixture.saved(), saved, "{case}");
    }
}

/// Live matching bound and legacy saved claims use their existing epochs.
#[test]
fn live_saved_epochs_reuse_same_run_and_legacy_claims() {
    for (binding, run) in [(Some(json!(RUN)), Some(RUN)), (None, None)] {
        let saved = json!({KEY:7});
        let fixture = Fixture::new(&saved, BTreeMap::from([(KEY, claimed(KEY, binding))]));
        let card = json!({"lane_admitted":true,"item_keys":[KEY]});
        let claims = fixture.admit(&card, run).unwrap();
        assert_eq!(claims.epochs(), &BTreeMap::from([(KEY.into(), 7)]));
        claims.keep();
        fixture.assert_calls(&["show demo:SAVED"]);
        assert_eq!(fixture.saved(), saved);
    }
}

/// Borrowed epochs still use the presented binding and the parent principal respectively.
#[test]
fn presented_and_parent_bound_claims_stay_out_of_the_guards_epochs() {
    let presented = "demo:PRESENTED";
    let parent = "demo:PARENT";
    let fixture = Fixture::new(
        &json!({}),
        BTreeMap::from([
            (presented, claimed(presented, Some(json!(RUN)))),
            (parent, claimed(parent, Some(json!(FOREIGN)))),
        ]),
    );
    let card =
        json!({"lane_admitted":true,"item_keys":[presented,parent],"claim_epochs":{presented:7}});
    let claims = for_run(
        Some(fixture.call.clone()),
        fixture.dir.path(),
        &card,
        &mut json!({"run_id":RUN}),
        BTreeMap::from([(parent.into(), "fixture-holder".into())]),
    )
    .unwrap();
    assert!(claims.epochs().is_empty());
    drop(claims);
    fixture.assert_calls(&["show demo:PRESENTED", "show demo:PARENT"]);
}

/// An omitted binding retains the existing handling of lapsed and already-open rows.
#[test]
fn unbound_saved_epochs_keep_their_existing_acquisition_path() {
    let mut lapsed = claimed(KEY, None);
    lapsed["lease_until"] = json!(EXPIRED);
    let open = json!({"key":KEY,"state":"open","epoch":7});
    for (show, expected) in [
        (
            lapsed,
            [
                "show demo:SAVED",
                "release demo:SAVED 7",
                "claim demo:SAVED",
            ]
            .as_slice(),
        ),
        (open, ["show demo:SAVED", "claim demo:SAVED"].as_slice()),
    ] {
        let fixture = Fixture::new(&json!({KEY:7}), BTreeMap::from([(KEY, show)]));
        let card = json!({"lane_admitted":true,"item_keys":[KEY]});
        let claims = fixture.admit(&card, None).unwrap();
        assert_eq!(claims.epochs().get(KEY), Some(&8));
        claims.keep();
        fixture.assert_calls(expected);
        assert_eq!(fixture.saved(), json!({KEY:8}));
    }
}

/// A later refusal reads the current key in order and rolls back only the earlier grant.
#[test]
fn a_bad_later_saved_epoch_rolls_back_an_earlier_new_claim() {
    let later = "demo:LATER";
    let saved = json!({KEY:7,later:7});
    let fixture = Fixture::new(
        &saved,
        BTreeMap::from([
            (KEY, claimed(KEY, Some(json!(FOREIGN)))),
            (later, claimed(later, None)),
        ]),
    );
    let card = json!({"lane_admitted":true,"item_keys":["demo:FRESH",KEY,later]});
    let err = fixture.admit(&card, Some(RUN)).unwrap_err();
    assert!(
        err.starts_with("keeper_claim_unknown: demo:SAVED:"),
        "{err}"
    );
    fixture.assert_calls(&[
        "claim demo:FRESH",
        "show demo:SAVED",
        "release demo:FRESH 8",
    ]);
    assert_eq!(fixture.saved(), saved);
}
