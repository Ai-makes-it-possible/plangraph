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
        "items":[{"key":item,"state":"open","epoch":6,"updated_at":EDITED,"priority":20,
                  "note":"wish: WISH-FIXTURE"}]})
        .to_string(),
    )
    .unwrap();
    fs::write(
        home.join("after"),
        json!({"head_seq":11, "items":[{"key":item,
        "state":"claimed","epoch":7,"claimed_by":"fixture-holder",
        "lease_until":"2099-01-01T00:00:00Z","updated_at":CLAIMED,"priority":20,
        "note":"wish: WISH-FIXTURE"}]})
        .to_string(),
    )
    .unwrap();
    write_ready_script(
        home,
        "curl",
        r#"#!/bin/sh
fields=
for last do
  case "$last" in fields=*) fields=${last#fields=} ;; esac
done
case "$last" in
  */v1/show) printf '%s' '{"work_exists":{"lanes":[]}}' ;;
  */v1/snapshot)
    snapshot="$FIXTURE_STATE/before"
    if [ -f "$FIXTURE_STATE/held" ]; then snapshot="$FIXTURE_STATE/after"; fi
    PICK_SNAPSHOT="$snapshot" PICK_SNAPSHOT_FIELDS="$fields" \
      "$PICK_SNAPSHOT_TEST" --exact "$PICK_SNAPSHOT_CASE" --nocapture | tail -n 1
    ;;
  */v1/events) cat "$FIXTURE_STATE/events" ;;
  *) exit 93 ;;
esac
"#,
    );
    write_ready_script(
        home,
        "pg",
        r#"#!/bin/sh
epoch=7
if [ -f "$FIXTURE_STATE/released" ]; then epoch=8; fi
case "$1" in
  whoami) printf '%s' '{"name":"fixture-holder"}' ;;
  claim-batch)
    test "$3" = "$FIXTURE_ITEM" || exit 94
    printf 'claim\n' >> "$FIXTURE_STATE/claims"
    touch "$FIXTURE_STATE/held"
    printf '{"results":[{"key":"%s","epoch":%s,"lease_until":"2099-01-01T00:00:00Z"}]}' "$3" "$epoch"
    ;;
  release)
    test "$3" = "$FIXTURE_ITEM" && test "$PG_EPOCH" = "$epoch" && rm "$FIXTURE_STATE/held" || exit 95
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
    let module = module_path!().split_once("::").unwrap().1;
    cmd.env("PATH", owner_path(state))
        .env("PICK_SNAPSHOT_TEST", std::env::current_exe().unwrap())
        .env(
            "PICK_SNAPSHOT_CASE",
            format!("{module}::keeper_snapshot_projection"),
        )
        .env("PG_URL", "http://fixture.invalid")
        .env("PG_TOKEN_FILE", state.join("token"))
        .env("FIXTURE_STATE", state)
        .env("FIXTURE_ITEM", item)
        .env("PLANGRAPH_HOST_NAME", "fixture-owner");
}

/// Apply Keeper's item field projection at the fixture's snapshot boundary.
#[test]
fn keeper_snapshot_projection() {
    let Some(path) = std::env::var_os("PICK_SNAPSHOT") else {
        return;
    };
    let fields = std::env::var("PICK_SNAPSHOT_FIELDS").unwrap();
    let mut snapshot: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    if !fields.is_empty() {
        for item in snapshot["items"].as_array_mut().unwrap() {
            item.as_object_mut()
                .unwrap()
                .retain(|key, _| key == "key" || fields.split(',').any(|field| field == key));
        }
    }
    println!("\n{snapshot}");
    std::process::exit(0);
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
        let snapshot: Value =
            serde_json::from_slice(&fs::read(home.join("before")).unwrap()).unwrap();
        let mut pick: chain_record::Receipt<chain_record::Pick> = serde_json::from_value(json!({
            "schema":1,"batch_id":BATCH,"writer_run_id":BATCH,"repository":"fixture/repo",
            "items":[{"key":ITEM,"revision":EDITED}],"time":"2026-12-26T11:20:45Z",
            "attempt":1,"state":"picked","wish":"WISH-FIXTURE","start_given_by":"fixture-coordinator",
            "card_digest":"1".repeat(64), "brief_digest":format!("{:x}",Sha256::digest(PROMPT)),
            "created":"2026-12-26T11:20:30Z","expires":"2026-12-26T12:20:30Z",
            "item_start_digest":chain_record::Pick::item_start_digest(&snapshot["items"][0])
        })).unwrap();
        let steps = json!({"repo":"fixture/repo","base":base,"origin":origin,"batch_key":BATCH});
        pick.pin_batch_steps(&steps).unwrap();
        let digest = pick.pick_digest();
        let card = json!({"repo":repo.path(),"push_ref":"refs/heads/lane/fixture","batch_id":BATCH,
            "item_keys":[ITEM],"base_ref":base,"chain_pick":pick,"pick_digest":digest,
            "pick_sender_host":"fixture-controller","batch_steps":steps});
        Self { state, repo, card }
    }

    /// Submit to the executable registration endpoint used by native_spawn on the receiving host.
    fn register(&self, run: &str, card: &Value) -> Result<Value, String> {
        self.send(self.request(run, card))
    }

    /// Build the registration input, with the test supplying start and starter PID if needed.
    fn request(&self, run: &str, card: &Value) -> Value {
        json!({"card":card,"prompt":PROMPT,"launch":{"places":1,"record":{
            "run_id":run,"run_kind":"native-codex","status":"running","role":"implement",
            "repo":self.repo.path(),"host":"fixture-owner"}}})
    }

    /// Run registration against the placed owner's state.
    fn send(&self, request: Value) -> Result<Value, String> {
        let home = self.state.path();
        lane_request_with(home, request, |cmd| {
            configure_owner(cmd, home, ITEM);
        })
    }
}

/// Resolve the transferred ref in the writer checkout before claiming its pinned commit.
#[test]
fn placement_ref_must_resolve_to_the_picked_base() {
    let launch = Placed::new();
    let pin = launch.card["base_ref"].as_str().unwrap();
    let placement = "refs/heads/plangraph-placement/fixture";
    let mut card = launch.card.clone();
    card["base_ref"] = json!(placement);
    let error = launch.register(RUN, &card).unwrap_err();
    assert!(error.contains("cannot resolve pick base ref"), "{error}");
    assert!(git_test_support::command(launch.repo.path())
        .args(["commit", "--allow-empty", "-qm", "another commit"])
        .status()
        .unwrap()
        .success());
    let point_at = |commit| {
        assert!(git_test_support::command(launch.repo.path())
            .args(["update-ref", placement, commit])
            .status()
            .unwrap()
            .success());
    };
    point_at("HEAD");
    let error = launch.register(RUN, &card).unwrap_err();
    assert!(error.contains("resolves to a different commit"), "{error}");
    assert!(!launch.state.path().join("claims").exists());
    point_at(pin);
    write_ready_script(
        launch.state.path(),
        "git",
        r#"#!/bin/sh
case "$*" in
  *refs/heads/plangraph-placement/fixture*)
    test ! -e "$FIXTURE_STATE/base-resolved" || exit 95
    touch "$FIXTURE_STATE/base-resolved"
    ;;
esac
exec /usr/bin/git "$@"
"#,
    );
    let response = launch.register(RUN, &card).unwrap();
    assert_eq!(response["registration"][1], true);
    assert!(launch.state.path().join("base-resolved").is_file());
    fs::remove_file(launch.state.path().join("git")).unwrap();
    let response = launch.register("run-retry", &card).unwrap();
    assert_eq!(response["registration"][1], false);
    card["base_ref"] = json!(pin);
    let error = launch.register("run-retry", &card).unwrap_err();
    assert!(
        error.contains("base ref differs from the saved launch"),
        "{error}"
    );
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

/// The placed Keeper login owns the new claim, even if the origin card names another login.
#[test]
fn a_pick_uses_the_placed_hosts_keeper_login() {
    let launch = Placed::new();
    let mut card = launch.card.clone();
    card["claimant"] = json!("fixture-coordinator");
    let response = launch.register(RUN, &card).unwrap();
    assert_eq!(response["registration"][1], true);
    let page = lifecycle::page(launch.state.path(), 0).unwrap();
    assert_eq!(
        page["rows"][0]["chain"]["admission.json"]["claimant"],
        "fixture-holder"
    );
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

/// A pick with a wish source can start once and retry after the unchanged claim is returned.
#[test]
fn a_retried_pick_keeps_its_wish_source_through_the_placed_snapshot() {
    let launch = Placed::new();
    let home = launch.state.path();
    fs::create_dir_all(home.join("runs").join(RUN).join("writer-supervisor.lock")).unwrap();
    let mut request = launch.request(RUN, &launch.card);
    request["launch"]["start"] = json!(true);
    request["launch"]["starter_pid"] = json!(std::process::id());
    let initial = launch.send(request).unwrap();
    assert_eq!(initial["registration"][1], true);
    assert_eq!(initial["registration"][0]["status"], "failed", "{initial}");
    assert_eq!(initial["handed_off"], false);
    assert!(home.join("released").exists());
    assert!(!home.join("held").exists());

    let mut card = launch.card.clone();
    card["chain_pick"]["previous_unstarted_run"] = json!(RUN);
    card["chain_pick"]["time"] = json!("2026-12-26T11:22:00Z");
    let mut before: Value =
        serde_json::from_slice(&fs::read(home.join("before")).unwrap()).unwrap();
    before["head_seq"] = json!(12);
    before["items"][0]["epoch"] = json!(7);
    before["items"][0]["updated_at"] = json!("2026-12-26T11:21:30Z");
    fs::write(home.join("before"), before.to_string()).unwrap();
    let mut after: Value = serde_json::from_slice(&fs::read(home.join("after")).unwrap()).unwrap();
    after["head_seq"] = json!(13);
    after["items"][0]["epoch"] = json!(8);
    after["items"][0]["updated_at"] = json!("2026-12-26T11:22:01Z");
    fs::write(home.join("after"), after.to_string()).unwrap();

    let retry = "run-retry";
    assert_eq!(
        launch.register(retry, &card).unwrap()["registration"][1],
        true
    );
    let receipt = chain_record::read::<chain_record::Admission>(home, retry)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.common.items[0].revision, EDITED);
    assert_eq!(receipt.detail.epochs[ITEM], 8);
    assert_eq!(
        fs::read_to_string(home.join("claims")).unwrap(),
        "claim\nclaim\n"
    );
}

/// A Keeper edit that is visible before the claim must result in no claim request.
#[test]
fn an_item_edited_before_the_claim_is_never_claimed() {
    for retry in [false, true] {
        let mut launch = Placed::new();
        let home = launch.state.path();
        let mut before: Value =
            serde_json::from_slice(&fs::read(home.join("before")).unwrap()).unwrap();
        before["items"][0]["updated_at"] = json!("2026-12-26T11:20:50Z");
        before["items"][0]["note"] = json!("wish: WISH-EDITED");
        fs::write(home.join("before"), before.to_string()).unwrap();
        if retry {
            launch.card["chain_pick"]["previous_unstarted_run"] = json!("run-unstarted");
        }
        let error = launch.register(RUN, &launch.card).unwrap_err();
        assert!(error.contains(ITEM), "{error}");
        assert!(!home.join("claims").exists());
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
