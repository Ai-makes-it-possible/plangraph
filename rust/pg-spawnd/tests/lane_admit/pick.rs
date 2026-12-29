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

struct LocalPick {
    state: tempfile::TempDir,
    repo: tempfile::TempDir,
    card: Value,
}

/// Answer the real Keeper verbs at a disposable owner's claim boundary.
fn install_keeper(home: &Path, item: &str) {
    fs::write(home.join("token"), "fixture-token").unwrap();
    fs::write(
        home.join("before"),
        json!({"items":[{"key":item,"state":"open","effective_state":"open","epoch":6,"updated_at":EDITED,"priority":20,
                  "note":"wish: WISH-FIXTURE"}]})
        .to_string(),
    )
    .unwrap();
    fs::write(
        home.join("after"),
        json!({"items":[{"key":item,
        "state":"claimed","effective_state":"claimed","epoch":7,"claimed_by":"fixture-holder",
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
body=
body_next=
for last do
  if [ "$body_next" = yes ]; then body=$last; body_next=; fi
  case "$last" in fields=*) fields=${last#fields=} ;; esac
  if [ "$last" = --data-raw ]; then body_next=yes; fi
done
case "$last" in
  */v1/show)
    snapshot="$FIXTURE_STATE/before"
    if [ -f "$FIXTURE_STATE/held" ]; then snapshot="$FIXTURE_STATE/after"; fi
    PICK_SNAPSHOT="$snapshot" PICK_SNAPSHOT_FIELDS=show \
      "$PICK_SNAPSHOT_TEST" --exact "$PICK_SNAPSHOT_CASE" --nocapture | tail -n 1
    ;;
  */v1/snapshot)
    snapshot="$FIXTURE_STATE/before"
    if [ -f "$FIXTURE_STATE/held" ]; then
      snapshot="$FIXTURE_STATE/after"
      if [ -f "$FIXTURE_STATE/after-prerequisite-edit" ]; then
        if [ -f "$FIXTURE_STATE/rival-read" ]; then
          snapshot="$FIXTURE_STATE/after-prerequisite-edit"
        fi
        touch "$FIXTURE_STATE/rival-read"
      fi
    fi
    PICK_SNAPSHOT="$snapshot" PICK_SNAPSHOT_FIELDS="$fields" \
      "$PICK_SNAPSHOT_TEST" --exact "$PICK_SNAPSHOT_CASE" --nocapture | tail -n 1
    ;;
  */v1/feeder_backoff\?fmt=json)
    printf '%s\n' "$body" >> "$FIXTURE_STATE/budget-writes"
    case "$body" in
      *'"op":"reserve"'*)
        if [ -f "$FIXTURE_STATE/budget-refusal" ]; then
          printf '{"granted":false,"refusals":[{"item_key":"%s","reason":"fixture_budget_exhausted"}]}' "$FIXTURE_ITEM"
        else printf '{"granted":true}'; fi ;;
      *'"op":"dispatch"'*) printf '{"dispatch":true}' ;;
      *'"op":"settle"'*)
        if [ -f "$FIXTURE_STATE/require-release-before-settlement" ] && [ -f "$FIXTURE_STATE/held" ]; then
          touch "$FIXTURE_STATE/settled-while-held"
        fi
        printf '{"settled":true}' ;;
      *) exit 98 ;;
    esac ;;
  *) exit 93 ;;
esac
"#,
    );
    write_ready_script(
        home,
        "pg",
        r#"#!/bin/sh
test "$PG_TOKEN_FILE" = "$FIXTURE_STATE/token" || exit 97
epoch=7
if [ -f "$FIXTURE_STATE/released" ]; then epoch=8; fi
if [ -f "$FIXTURE_STATE/epoch" ]; then epoch=$(cat "$FIXTURE_STATE/epoch"); fi
case "$1" in
  whoami) printf '%s' '{"name":"fixture-holder"}' ;;
  claim-batch)
    test "$3" = "$FIXTURE_ITEM" || exit 94
    printf 'claim\n' >> "$FIXTURE_STATE/claims"
    touch "$FIXTURE_STATE/held"
    printf '{"results":[{"key":"%s","epoch":%s,"lease_until":"2099-01-01T00:00:00Z"}]}' "$3" "$epoch"
    ;;
  heartbeat-batch)
    test "$2" = --json && test "$3" = --claim && test "$4" = "$FIXTURE_ITEM" && test "$5" = "$epoch" && test -f "$FIXTURE_STATE/held" || exit 95
    if [ "$FIXTURE_CLAIM_SERVICE" = 1 ]; then
      touch "$FIXTURE_STATE/service-renewed"
    elif [ -f "$FIXTURE_STATE/wait-for-service-renew" ]; then
      for attempt in $(seq 150); do
        [ -f "$FIXTURE_STATE/service-renewed" ] && break
        sleep .1
      done
      test -f "$FIXTURE_STATE/service-renewed" || exit 95
    fi
    printf '{"results":[{"key":"%s","epoch":%s,"lease_until":"2099-01-01T00:00:00Z"}]}' "$4" "$epoch"
    ;;
  release)
    test "$3" = "$FIXTURE_ITEM" && test "$PG_EPOCH" = "$epoch" && rm "$FIXTURE_STATE/held" || exit 95
    touch "$FIXTURE_STATE/released"
    if [ "$FIXTURE_CLAIM_SERVICE" = 1 ]; then touch "$FIXTURE_STATE/service-returned"; fi
    printf '{}'
    ;;
  *) exit 96 ;;
esac
"#,
    );
}

/// Choose the local host's tools and Keeper login.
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
    if fields == "show" {
        snapshot = snapshot["items"][0].clone();
        snapshot["work_exists"] = json!({"lanes":[]});
        snapshot.as_object_mut().unwrap().remove("updated_at");
    } else if !fields.is_empty() {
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

impl LocalPick {
    /// Run the local launcher with the same Keeper verb boundaries as a real batch claim.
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
        fs::create_dir_all(repo.path().join("docs/specs")).unwrap();
        fs::write(
            repo.path().join("docs/specs/ONE.card.yaml"),
            "cards:\n  ONE:\n    write_set: [src/fixture.rs]\n",
        )
        .unwrap();
        install_keeper(home, ITEM);
        let mut snapshot: Value =
            serde_json::from_slice(&fs::read(home.join("before")).unwrap()).unwrap();
        snapshot["items"][0]["depends_on"] = json!(["demo:INPUT"]);
        fs::write(home.join("before"), snapshot.to_string()).unwrap();
        let after = home.join("after");
        let mut claimed: Value = serde_json::from_slice(&fs::read(&after).unwrap()).unwrap();
        claimed["items"][0]["depends_on"] = snapshot["items"][0]["depends_on"].clone();
        claimed["items"].as_array_mut().unwrap().push(json!({
            "key":"demo:INPUT","state":"done","owner":"fixture-owner"
        }));
        fs::write(after, claimed.to_string()).unwrap();
        let steps = json!({"repo":"fixture/repo","base":base,"origin":origin,"batch_key":BATCH,"writer_cap":1});
        let mut card = json!({"repo":repo.path(),"push_ref":"refs/heads/lane/fixture","batch_id":BATCH,
            "item_keys":[ITEM],"base_ref":"refs/heads/main",
            "writer_status_path":home.join("fixture-status.txt"),
            "run_kind":"native-codex","writer_cap":1,"batch_steps":steps,"files":["src/fixture.rs"]});
        let input = json!({"card":card,"brief":PROMPT});
        let mut pick: chain_record::Receipt<chain_record::Pick> = serde_json::from_value(json!({
            "schema":1,"batch_id":BATCH,"writer_run_id":BATCH,"repository":"fixture/repo",
            "items":[{"key":ITEM,"revision":EDITED}],"time":"2026-12-26T11:20:45Z",
            "attempt":1,"state":"picked","wish":"WISH-FIXTURE","start_given_by":"fixture-coordinator",
            "reason":chain_record::PICK_REASON,
            "card_digest":chain_record::Pick::card_digest(&card),
            "brief_digest":format!("{:x}",Sha256::digest(PROMPT)),
            "created":"2026-12-26T11:20:30Z","expires":"2026-12-26T12:20:30Z",
            "item_start_digest":chain_record::Pick::item_start_digest(&snapshot["items"][0]),
            "item_epoch":snapshot["items"][0]["epoch"]
        })).unwrap();
        pick.pin_batch_steps(&steps).unwrap();
        card["pick_digest"] = json!(pick.pick_digest());
        card["chain_pick"] = json!(pick);
        let launch = Self { state, repo, card };
        launch.store(&launch.card);
        fs::write(launch.input_path(), input.to_string()).unwrap();
        launch
    }

    /// Locate the sealed launch input next to the fixture's pick receipt.
    fn input_path(&self) -> std::path::PathBuf {
        chain_record::feeder_pick_state(self.state.path())
            .join("runs")
            .join(BATCH)
            .join(chain_record::PICK_INPUT_FILE)
    }

    fn store(&self, card: &Value) {
        let mut receipt: chain_record::Receipt<chain_record::Pick> =
            serde_json::from_value(card["chain_pick"].clone()).unwrap();
        let store = chain_record::feeder_pick_state(self.state.path());
        if let Some(previous) = chain_record::read::<chain_record::Pick>(&store, BATCH).unwrap() {
            receipt.common.attempt = previous.common.attempt + 1;
        }
        receipt.common.state = "dispatching".into();
        chain_record::write(&store, &receipt).unwrap();
    }

    /// Submit to the executable registration endpoint used by native_spawn on this computer.
    fn register(&self, run: &str, card: &Value) -> Result<Value, String> {
        self.send(self.request(run, card))
    }

    /// Build the registration input, with the test supplying start and starter PID if needed.
    fn request(&self, run: &str, card: &Value) -> Value {
        json!({"card":card,"prompt":PROMPT,"launch":{"places":1,
            "admission_until":super::local_cutoff(180.0),"record":{
            "run_id":run,"run_kind":"native-codex","status":"running","role":"implement",
            "repo":self.repo.path(),"host":"fixture-owner"}}})
    }

    /// Run registration against the local owner's state.
    fn send(&self, request: Value) -> Result<Value, String> {
        let home = self.state.path();
        lane_request_with(home, request, |cmd| {
            configure_owner(cmd, home, ITEM);
            cmd.env("HOME", home);
        })
    }
}

/// Another writer's overlapping claim becomes visible only after this pick acquires its epoch.
#[test]
fn named_pick_returns_its_grant_on_a_post_claim_rival() {
    let launch = LocalPick::new();
    let home = launch.state.path();
    let path = home.join("after");
    let mut snapshot: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    snapshot["items"].as_array_mut().unwrap().push(json!({
        "key":"demo:RIVAL","state":"claimed","epoch":29,"claimed_by":"another-writer",
        "lease_until":"2099-01-01T00:00:00Z","note":"files: [\"src\"]"
    }));
    fs::write(path, snapshot.to_string()).unwrap();
    let refusal = launch.register(RUN, &launch.card).unwrap_err();
    assert!(
        refusal.contains("files_reserved_by:demo:RIVAL"),
        "{refusal}"
    );
    assert!(home.join("released").is_file());
    assert!(!home.join("held").exists());
    assert!(!home.join("runs").join(RUN).join("record.json").exists());
}

/// A dependency can reopen after the rival read while the claimed item stays the same.
#[test]
fn named_pick_rechecks_prerequisites_after_claim() {
    let launch = LocalPick::new();
    let home = launch.state.path();
    let path = home.join("after");
    let mut snapshot: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    snapshot["items"][1]["state"] = json!("open");
    fs::write(home.join("after-prerequisite-edit"), snapshot.to_string()).unwrap();
    let refusal = launch.register(RUN, &launch.card).unwrap_err();
    assert!(refusal.contains("dependency_open"), "{refusal}");
    assert!(home.join("released").is_file());
    assert!(!home.join("held").exists());
}

/// A Keeper refusal of the post-claim budget prevents registration and returns the epoch.
#[test]
fn named_pick_requires_a_keeper_budget_reservation() {
    let launch = LocalPick::new();
    let home = launch.state.path();
    fs::write(home.join("budget-refusal"), []).unwrap();
    let refusal = launch.register(RUN, &launch.card).unwrap_err();
    assert!(refusal.contains("fixture_budget_exhausted"), "{refusal}");
    assert!(home.join("released").is_file());
    assert!(!home.join("runs").join(RUN).join("record.json").exists());
}

/// A registration fault after dispatch spends the named start on its exact epoch.
#[test]
fn a_named_registration_fault_settles_a_failed_start() {
    let launch = LocalPick::new();
    let home = launch.state.path();
    let run = home.join("runs").join(RUN);
    fs::create_dir_all(run.join("native-request.json")).unwrap();
    let refusal = launch.register(RUN, &launch.card).unwrap_err();
    assert!(refusal.contains("native-request.json"), "{refusal}");
    assert!(home.join("released").is_file());
    assert!(!run.join("record.json").exists());
    let writes = fs::read_to_string(home.join("budget-writes")).unwrap();
    let operations: Vec<Value> = writes
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(operations.len(), 3, "{writes}");
    assert_eq!(operations[0]["op"], "reserve");
    assert_eq!(operations[0]["members"], json!([{"key":ITEM,"epoch":7}]));
    assert_eq!(operations[1]["op"], "dispatch");
    assert_eq!(operations[2]["op"], "settle");
    assert_eq!(operations[2]["outcome"], "failure");
    assert_eq!(operations[2]["attempt"], operations[1]["attempt"]);
    assert_eq!(operations[1]["attempt"], operations[0]["attempt"]);
}

/// A carried authorization cannot substitute for the local store.
#[test]
fn registration_requires_the_pick_in_this_computers_store() {
    let launch = LocalPick::new();
    let state = launch.state.path();
    fs::remove_file(
        chain_record::feeder_pick_state(state)
            .join("runs")
            .join(BATCH)
            .join("chain/pick.json"),
    )
    .unwrap();
    assert_eq!(
        launch.register(RUN, &launch.card).unwrap_err(),
        "This pick is not stored on this computer."
    );
    assert!(!state.join("claims").exists());
}

#[test]
fn a_pick_assigned_elsewhere_names_the_computer_before_claiming() {
    let launch = LocalPick::new();
    let mut card = launch.card.clone();
    card["host"] = json!("fixture-other");
    let refusal = launch.register(RUN, &card).unwrap_err();
    assert_eq!(refusal,
        "batch card called on fixture-owner is assigned to fixture-other. Please start it on fixture-other");
    assert!(!launch.state.path().join("claims").exists());
}

#[test]
fn registration_refuses_a_changed_roster_or_steps_before_claiming() {
    let launch = LocalPick::new();
    for (field, value, reason) in [
        ("item_keys", json!([ITEM, "demo:TWO"]), "pick roster"),
        (
            "batch_steps",
            json!({"repo":"fixture/repo","batch_key":BATCH}),
            "pick batch steps",
        ),
        ("base_ref", json!("refs/heads/another"), "pick base ref"),
    ] {
        let mut card = launch.card.clone();
        card[field] = value;
        let refusal = launch.register(RUN, &card).unwrap_err();
        assert!(refusal.contains(reason), "{refusal}");
        assert!(!launch.state.path().join("claims").exists());
    }
}

/// Changing the branch on a sealed pick must fail before Keeper receives a claim.
#[test]
fn registration_refuses_a_changed_pick_branch_before_claiming() {
    let launch = LocalPick::new();
    let mut card = launch.card.clone();
    card["push_ref"] = json!("refs/heads/lane/another");
    let refusal = launch.register(RUN, &card).unwrap_err();
    assert_eq!(refusal, "pick branch differs from the stored card");
    assert!(!launch.state.path().join("claims").exists());

    let path = launch.input_path();
    let mut input = pg_worker_core::run::record_file::read_json(&path).unwrap();
    input["card"]["push_ref"] = card["push_ref"].clone();
    fs::write(path, input.to_string()).unwrap();
    assert_eq!(
        launch.register(RUN, &card).unwrap_err(),
        "pick_digest_changed"
    );
    assert!(!launch.state.path().join("claims").exists());
}

/// The owner cannot accept a picked card with its route or cap changed after sealing.
#[test]
fn a_pick_cannot_change_route_or_remove_its_cap() {
    let launch = LocalPick::new();
    for (field, value, reason) in [
        ("run_kind", json!("session"), "Linux native batch route"),
        ("writer_cap", json!(null), "pick writer cap"),
    ] {
        let mut card = launch.card.clone();
        card[field] = value;
        let error = launch.register(RUN, &card).unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
    assert!(!launch.state.path().join("claims").exists());
}

/// An ordinary writer registered after the pick was recorded can use its last policy slot.
#[test]
fn a_pick_counts_an_existing_writer_against_the_feeder_cap() {
    let launch = LocalPick::new();
    let state = launch.state.path();
    let path = state.join("runs/run-ordinary/record.json");
    lifecycle::publish(
        state,
        &path,
        &json!({
            "run_id":"run-ordinary","role":"implement","status":"running","run_kind":"native-codex"
        }),
    )
    .unwrap();
    let mut request = launch.request(RUN, &launch.card);
    request["launch"]["places"] = json!(2);
    let error = launch.send(request).unwrap_err();
    assert!(error.contains("no_writer_place"), "{error}");
    assert_eq!(fs::read_to_string(state.join("claims")).unwrap(), "claim\n");
    assert!(state.join("released").exists());
    assert!(!state.join("held").exists());
    assert!(!state.join("runs").join(RUN).join("record.json").exists());
}

/// The first owner lifecycle row already carries the launcher's pick and original item revision.
#[test]
fn registration_publishes_the_pick_on_its_owner() {
    let launch = LocalPick::new();
    let registration = launch.register(RUN, &launch.card).unwrap();
    assert_eq!(registration["registration"][1], true);
    let directory = launch.state.path().join("runs").join(RUN);
    let status = json!(directory.join("reviews/status.txt"));
    assert_eq!(
        registration["registration"][0]["writer_status_path"],
        status
    );
    let private =
        pg_worker_core::run::record_file::read_json(&directory.join("native-request.json"))
            .unwrap();
    assert_eq!(private["record"]["writer_status_path"], status);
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
fn a_pick_uses_the_local_keeper_login() {
    let launch = LocalPick::new();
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

/// Check content changes at the real claim admission boundary.
fn refused_content_edit(field: &str, value: Value) {
    let launch = LocalPick::new();
    let home = launch.state.path();
    let mut after: Value = serde_json::from_slice(&fs::read(home.join("after")).unwrap()).unwrap();
    after["items"][0][field] = value;
    fs::write(home.join("after"), after.to_string()).unwrap();
    let error = launch.register(RUN, &launch.card).unwrap_err();
    assert!(error.contains(ITEM), "{error}");
    assert!(home.join("released").exists());
    assert!(!home.join("held").exists());
    assert!(!home.join("runs/run-writer/record.json").exists());
}

#[test]
fn a_changed_host_returns_the_claim() {
    refused_content_edit("host", json!("fixture-other"));
}

/// A claim and return after selection invalidates the first grant even with unchanged content.
#[test]
fn a_first_pick_refuses_an_intervening_claim_epoch() {
    let launch = LocalPick::new();
    let home = launch.state.path();
    for (file, epoch) in [("before", 7), ("after", 8)] {
        let mut snapshot: Value =
            serde_json::from_slice(&fs::read(home.join(file)).unwrap()).unwrap();
        snapshot["items"][0]["epoch"] = json!(epoch);
        fs::write(home.join(file), snapshot.to_string()).unwrap();
    }
    fs::write(home.join("epoch"), "8").unwrap();

    let error = launch.register(RUN, &launch.card).unwrap_err();
    assert!(error.contains("pick revision changed"), "{error}");
    assert!(home.join("released").exists());
    assert!(!home.join("held").exists());
    assert!(!home.join("runs").join(RUN).join("chain/pick.json").exists());
}

#[test]
fn a_changed_description_returns_the_claim() {
    refused_content_edit("description", json!("New instructions"));
}

/// A change to the done criterion invalidates the pick and returns the claim.
#[test]
fn a_changed_done_criterion_returns_the_claim() {
    refused_content_edit("done_criteria", json!("A different result is required."));
}

#[test]
fn a_changed_dependency_returns_the_claim() {
    refused_content_edit("depends_on", json!(["demo:DEPENDENCY"]));
}

#[test]
fn a_changed_card_returns_the_claim() {
    refused_content_edit("card", json!({"title":"Changed card"}));
}

/// A lease heartbeat or evidence from another principal leaves the selected content intact.
#[test]
fn claim_heartbeat_and_evidence_preserve_the_pick() {
    for (field, value) in [
        ("epoch", json!(7)),
        ("lease_until", json!("2099-02-01T00:00:00Z")),
        ("evidence", json!([{"actor":"fixture-other","kind":"test"}])),
    ] {
        let launch = LocalPick::new();
        let home = launch.state.path();
        let mut after: Value =
            serde_json::from_slice(&fs::read(home.join("after")).unwrap()).unwrap();
        after["items"][0][field] = value;
        after["items"][0]["updated_at"] = json!("2026-12-26T11:22:00Z");
        fs::write(home.join("after"), after.to_string()).unwrap();
        let registration = launch.register(RUN, &launch.card).unwrap();
        assert_eq!(registration["registration"][1], true, "{field}");
        let receipt = chain_record::read::<chain_record::Admission>(home, RUN)
            .unwrap()
            .unwrap();
        assert_eq!(receipt.common.items[0].revision, EDITED, "{field}");
    }
}

/// A pick with a wish source can start once and retry after the unchanged claim is returned.
#[test]
fn a_retried_pick_keeps_its_wish_source_through_the_local_snapshot() {
    let launch = LocalPick::new();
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
    let mut after: Value = serde_json::from_slice(&fs::read(home.join("after")).unwrap()).unwrap();
    after["items"][0]["epoch"] = json!(9);
    fs::write(home.join("after"), after.to_string()).unwrap();
    fs::write(home.join("epoch"), "9").unwrap();
    launch.store(&card);
    let error = launch.register("run-foreignepoch", &card).unwrap_err();
    assert!(error.contains("pick revision changed"), "{error}");
    assert!(!home.join("held").exists());
    fs::remove_file(home.join("epoch")).unwrap();
    after["items"][0]["epoch"] = json!(8);
    fs::write(home.join("after"), after.to_string()).unwrap();

    launch.store(&card);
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
        "claim\nclaim\nclaim\n"
    );
}

/// Every pick field is bound to the digest before a claim or replay can be accepted.
#[test]
fn registration_refuses_a_mismatched_pick_digest() {
    let launch = LocalPick::new();
    let mut card = launch.card.clone();
    card["pick_digest"] = json!("0".repeat(64));
    let error = launch.register(RUN, &card).unwrap_err();
    assert!(error.contains("pick digest"), "{error}");
    assert!(!launch.state.path().join("held").exists());
}

#[path = "pick_handoff.rs"]
mod handoff;
