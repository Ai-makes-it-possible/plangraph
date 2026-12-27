use super::*;
use pg_worker_core::{
    executable_test_support::write_ready_script,
    git_test_support,
    run::{chain_record, lifecycle},
};
use sha2::{Digest, Sha256};

const ITEM: &str = "demo:ONE";
const BATCH: &str = "run-pick";
const RUN: &str = "run-writer";
const PROMPT: &str = "Plan item: demo:ONE";
const EDITED: &str = "2026-12-26T11:20:30Z";
const CLAIMED: &str = "2026-12-26T11:21:00Z";

struct Placed {
    state: tempfile::TempDir,
    repo: tempfile::TempDir,
    card: Value,
}

/// Answer the real Keeper verbs at a disposable owner's claim boundary.
fn install_keeper(home: &Path, item: &str) {
    fs::write(home.join("token"), "fixture-token").unwrap();
    fs::write(
        home.join("before"),
        json!({"head_seq":10,
        "items":[{"key":item,"state":"open","epoch":6,"updated_at":EDITED}]})
        .to_string(),
    )
    .unwrap();
    fs::write(
        home.join("after"),
        json!({"head_seq":11, "items":[{"key":item,
        "state":"claimed","epoch":7,"claimed_by":"fixture-holder",
        "lease_until":"2099-01-01T00:00:00Z","updated_at":CLAIMED}]})
        .to_string(),
    )
    .unwrap();
    write_ready_script(
        home,
        "curl",
        r#"#!/bin/sh
for last do :; done
case "$last" in
  */v1/show) printf '%s' '{"work_exists":{"lanes":[]}}' ;;
  */v1/snapshot) if [ -f "$FIXTURE_STATE/held" ]; then cat "$FIXTURE_STATE/after"; else cat "$FIXTURE_STATE/before"; fi ;;
  */v1/events) cat "$FIXTURE_STATE/events" ;;
  *) exit 93 ;;
esac
"#,
    );
    write_ready_script(
        home,
        "pg",
        r#"#!/bin/sh
case "$1" in
  whoami) printf '%s' '{"name":"fixture-holder"}' ;;
  claim-batch)
    test "$3" = "$FIXTURE_ITEM" || exit 94
    touch "$FIXTURE_STATE/held"
    printf '{"results":[{"key":"%s","epoch":7,"lease_until":"2099-01-01T00:00:00Z"}]}' "$3"
    ;;
  release)
    test "$3" = "$FIXTURE_ITEM" && test "$PG_EPOCH" = 7 && rm "$FIXTURE_STATE/held" || exit 95
    touch "$FIXTURE_STATE/released"
    printf '{}'
    ;;
  *) exit 96 ;;
esac
"#,
    );
}

/// Choose the placed host's tools and Keeper login.
fn configure_owner(cmd: &mut Command, state: &Path, item: &str) {
    cmd.env("PATH", owner_path(state))
        .env("PG_URL", "http://fixture.invalid")
        .env("PG_TOKEN_FILE", state.join("token"))
        .env("FIXTURE_STATE", state)
        .env("FIXTURE_ITEM", item)
        .env("PLANGRAPH_HOST_NAME", "fixture-owner");
}

/// Keep the launched supervisor on the same fixture tools as registration.
fn owner_path(state: &Path) -> std::ffi::OsString {
    std::env::join_paths([state, Path::new("/usr/bin"), Path::new("/bin")]).unwrap()
}

impl Placed {
    /// Run the placed launcher with the same Keeper verb boundaries as a real batch claim.
    fn new() -> Self {
        let state = tempfile::tempdir().unwrap();
        let repo = git_test_support::main_checkout();
        let home = state.path();
        let origin = "git@example.invalid:fixture/repo.git";
        assert!(git_test_support::command(repo.path())
            .args(["remote", "add", "origin", origin])
            .status()
            .unwrap()
            .success());
        let rev = git_test_support::command(repo.path())
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        let base = std::str::from_utf8(&rev.stdout).unwrap().trim();
        install_keeper(home, ITEM);
        let pick = json!({
            "schema":1,"batch_id":BATCH,"writer_run_id":BATCH,"repository":"fixture/repo",
            "items":[{"key":ITEM,"revision":EDITED}],"time":"2026-12-26T11:20:45Z",
            "attempt":1,"state":"picked","wish":"WISH-FIXTURE","start_given_by":"fixture-coordinator",
            "card_digest":"1".repeat(64), "brief_digest":format!("{:x}",Sha256::digest(PROMPT)),
            "created":"2026-12-26T11:20:30Z","expires":"2026-12-26T12:20:30Z"
        });
        let digest = format!(
            "{:x}",
            Sha256::digest(
                json!([
                    pick["schema"],
                    pick["batch_id"],
                    pick["repository"],
                    pick["items"],
                    pick["wish"],
                    pick["card_digest"],
                    pick["brief_digest"],
                    pick["created"],
                    pick["expires"]
                ])
                .to_string()
            )
        );
        let card = json!({"repo":repo.path(),"push_ref":"refs/heads/lane/fixture","batch_id":BATCH,
            "item_keys":[ITEM],"base_ref":base,"chain_pick":pick,"pick_digest":digest,
            "batch_steps":{"repo":"fixture/repo","base":base,"origin":origin,"batch_key":BATCH}});
        Self { state, repo, card }
    }

    /// Submit to the executable registration endpoint used by native_spawn on the receiving host.
    fn register(&self, run: &str, card: &Value) -> Result<Value, String> {
        let request = json!({"card":card,"prompt":PROMPT,"launch":{"places":1,"record":{
            "run_id":run,"run_kind":"native-codex","status":"running","role":"implement",
            "repo":self.repo.path(),"host":"fixture-owner"}}});
        self.send(request)
    }

    /// Run a registration or supervisor abort against the placed owner's state.
    fn send(&self, request: Value) -> Result<Value, String> {
        let home = self.state.path();
        lane_request_with(home, request, |cmd| {
            configure_owner(cmd, home, ITEM);
        })
    }
}

/// The first owner lifecycle row already carries the launcher's pick and original item revision.
#[test]
fn registration_publishes_the_pick_on_its_owner() {
    let launch = Placed::new();
    let registration = launch.register(RUN, &launch.card).unwrap();
    assert_eq!(registration["registration"][1], true);
    let receipt = chain_record::read::<chain_record::Pick>(launch.state.path(), RUN)
        .unwrap()
        .expect("launcher must publish chain/pick.json");
    assert_eq!(receipt.common.writer_run_id, RUN);
    assert_eq!(receipt.common.batch_id, BATCH);
    assert_eq!(receipt.detail.start_given_by, "fixture-coordinator");
    let page = lifecycle::page(launch.state.path(), 0).unwrap();
    let row = &page["rows"][0];
    assert_eq!(row["chain"]["pick.json"], json!(receipt));
    assert_eq!(
        row["chain"]["admission.json"]["items"][0]["revision"],
        EDITED
    );

    assert_eq!(
        launch.register("run-retry", &launch.card).unwrap()["registration"][1],
        false
    );
    let mut changed = launch.card.clone();
    changed["chain_pick"]["start_given_by"] = json!("another-coordinator");
    assert!(launch.register("run-retry", &changed).is_err());
}

/// An edit inside the claim window releases just the epoch obtained by that registration.
#[test]
fn changed_revision_after_claim_prevents_registration() {
    let launch = Placed::new();
    let home = launch.state.path();
    let mut after: Value = serde_json::from_slice(&fs::read(home.join("after")).unwrap()).unwrap();
    after["head_seq"] = json!(12);
    after["items"][0]["updated_at"] = json!("2026-12-26T11:22:00Z");
    fs::write(home.join("after"), after.to_string()).unwrap();
    fs::write(home.join("events"), json!({"rows":[
        {"seq":11,"key":ITEM,"type":"claimed","actor":"fixture-holder","payload":{"epoch":7},"ts":CLAIMED},
        {"seq":12,"key":ITEM,"type":"item_updated"}],"next_cursor":12,"more":false}).to_string()).unwrap();
    let error = launch.register(RUN, &launch.card).unwrap_err();
    assert!(error.contains(ITEM), "{error}");
    assert!(home.join("released").exists());
    assert!(!home.join("held").exists());
    assert!(!home.join("runs/run-writer/record.json").exists());
}

/// A different item's event can share the claim window without invalidating the pick.
#[test]
fn unrelated_keeper_events_preserve_the_pick() {
    let launch = Placed::new();
    let home = launch.state.path();
    let mut after: Value = serde_json::from_slice(&fs::read(home.join("after")).unwrap()).unwrap();
    after["head_seq"] = json!(12);
    fs::write(home.join("after"), after.to_string()).unwrap();
    fs::write(home.join("events"), json!({"rows":[
        {"seq":11,"key":"demo:OTHER","type":"item_updated"},
        {"seq":12,"key":ITEM,"type":"claimed","actor":"fixture-holder","payload":{"epoch":7},"ts":CLAIMED}
    ],"next_cursor":12,"more":false}).to_string()).unwrap();
    let registration = launch.register(RUN, &launch.card).unwrap();
    assert_eq!(registration["registration"][1], true);
    let receipt = chain_record::read::<chain_record::Admission>(home, RUN)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.common.items[0].revision, EDITED);
}

/// The placed host accepts a returned revision only while the selected inputs still agree.
#[test]
fn a_retried_pick_checks_the_current_item_at_the_placed_owner() {
    for edited in [false, true] {
        let launch = Placed::new();
        let home = launch.state.path();
        let mut before: Value =
            serde_json::from_slice(&fs::read(home.join("before")).unwrap()).unwrap();
        let mut card = launch.card.clone();
        let mut pick: chain_record::Receipt<chain_record::Pick> =
            serde_json::from_value(card["chain_pick"].clone()).unwrap();
        pick.detail.item_start_digest =
            Some(chain_record::Pick::item_start_digest(&before["items"][0]));
        pick.detail.previous_unstarted_run = Some("run-unstarted".into());
        pick.common.time = "2026-12-26T11:20:55Z".parse().unwrap();
        card["pick_digest"] = json!(pick.pick_digest());
        card["chain_pick"] = json!(pick);
        before["items"][0]["updated_at"] = json!("2026-12-26T11:20:50Z");
        if edited {
            before["items"][0]["depends_on"] = json!(["demo:DEPENDENCY"]);
        }
        fs::write(home.join("before"), before.to_string()).unwrap();

        let result = launch.register(RUN, &card);
        if edited {
            let error = result.unwrap_err();
            assert!(error.contains(ITEM), "{error}");
            assert!(home.join("released").exists());
        } else {
            assert_eq!(result.unwrap()["registration"][1], true);
            let receipt = chain_record::read::<chain_record::Admission>(home, RUN)
                .unwrap()
                .unwrap();
            assert_eq!(receipt.common.items[0].revision, EDITED);
        }
    }
}

/// Every pick field is bound to the digest before a claim or replay can be accepted.
#[test]
fn registration_refuses_a_mismatched_pick_digest() {
    let launch = Placed::new();
    let mut card = launch.card.clone();
    card["pick_digest"] = json!("0".repeat(64));
    let error = launch.register(RUN, &card).unwrap_err();
    assert!(error.contains("pick digest"), "{error}");
    assert!(!launch.state.path().join("held").exists());
}

#[path = "pick_handoff.rs"]
mod handoff;
