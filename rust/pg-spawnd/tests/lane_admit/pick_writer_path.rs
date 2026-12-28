//! Follow a named feeder pick into its owned worktree and writer turn.
use super::*;

/// Run fixture Git and return its output, with isolated commit identity.
fn git_at(path: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(path).args(args).output().unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().into()
}

/// Exercise transport with a real forge repository and the registered hosted identity.
fn install_forge(feeder: &Feeder) {
    let root = feeder.at("");
    let forge = feeder.at("fixture-origin.git");
    git_at(&root, &["init", "--bare", forge.to_str().unwrap()]);
    git_at(
        &root,
        &["push", forge.to_str().unwrap(), "HEAD:refs/heads/main"],
    );
    fs::rename(feeder.at("bin/git"), feeder.at("bin/fixture-git")).unwrap();
    feeder.script("git", r#"
fixture_bin=${0%/*}
for arg do
    case "$arg" in
        fetch|push|ls-remote)
            exec "$fixture_bin/fixture-git" -c "url.$fixture_bin/../fixture-origin.git.insteadOf=https://example.invalid/demo/project" "$@" ;;
    esac
done
exec "$fixture_bin/fixture-git" "$@"
"#);
    fs::rename(
        feeder.at("bin/plangraph"),
        feeder.at("bin/fixture-plangraph"),
    )
    .unwrap();
    feeder.script(
        "plangraph",
        r#"
if [ "$1" = fast-checks ]; then
    PICK_CHECKOUT="$PWD" "$PICK_TEST_BIN" --exact "$PICK_STAMP_CASE"
    exit $?
fi
exec "$HOME/bin/fixture-plangraph" "$@"
"#,
    );
    feeder.script("codex", r#"
case "$1" in
    --version) printf 'codex-cli 0.169.0\n'; exit ;;
    sandbox)
        while [ "$#" -gt 0 ] && [ "$1" != -- ]; do shift; done
        shift
        exec "$@" ;;
    exec) ;;
    *) exit 1 ;;
esac
prompt=$(/bin/cat)
status=$(printf '%s\n' "$prompt" | sed -n 's/^STATUS_FILE: //p')
test -n "$status" || exit 41
git rev-parse HEAD > "$HOME/writer-started-at" || exit 42
printf '%s\n' 'DONE plangraph:AAA-1 fixture' > "$status" || exit 43
git -c user.name=fixture -c user.email=fixture@example.invalid commit --allow-empty -qm 'Fixture writer change' || exit 44
printf '%s\n' '{"type":"thread.started","thread_id":"fixture-writer"}' '{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}'
"#);
    fs::create_dir_all(feeder.at(".codex")).unwrap();
    feeder.write(".codex/config.toml", "approval_policy = 'never'\n");
}

/// Publish the same green receipt the owned fast-check command publishes.
#[test]
fn fixture_pick_fast_checks() {
    let Ok(checkout) = env::var("PICK_CHECKOUT") else {
        return;
    };
    let cwd = Path::new(&checkout);
    let head = git_at(cwd, &["rev-parse", "HEAD"]);
    pg_worker_core::fast_check_stamp::publish(
        cwd,
        &head,
        &[pg_worker_core::fast_check_stamp::Check {
            label: "fixture".into(),
            rc: 0,
            seconds: 0.0,
        }],
    )
    .unwrap();
}

/// Run one fresh service maintenance pass with the ordinary local spawner settings.
fn claim_service(feeder: &Feeder, socket: &str, ready: impl Fn() -> bool) {
    let state = feeder.at(".local/state/plangraph");
    let directory = feeder.at(socket);
    pg_worker_core::run::record_io::create_private_dir(&directory).unwrap();
    let mut command = feeder.command_for(spawnd_env::spawnd_binary().as_os_str());
    configure_owner(&mut command, &state, KEY);
    command
        .args(["serve", "--state"])
        .arg(&state)
        .arg("--socket")
        .arg(directory.join("sock"))
        .env("FIXTURE_CLAIM_SERVICE", "1");
    let mut daemon =
        pg_worker_core::test_process::start(&command, pg_worker_core::test_process::Streams::Live)
            .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(
            !daemon.exited().unwrap() && Instant::now() < deadline,
            "claim service did not finish {socket}; {}",
            spawn_diagnostic(feeder)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_named_local_start_runs_the_stored_batch_steps_once() {
    check_named_local_start(false);
}

/// The service's Keeper login can maintain and return the epoch acquired by the named launch.
#[test]
fn a_named_local_start_uses_the_services_keeper_login_through_release() {
    check_named_local_start(true);
}

/// A force-moved branch cannot supply the saved pick's base.
#[test]
fn a_named_pick_refuses_a_commit_outside_main_and_returns_its_claim() {
    let feeder = local_feeder();
    install_forge(&feeder);
    let build = tempfile::tempdir().unwrap();
    let (code, trial) = feed(
        &feeder,
        build.path(),
        &["--live-facts", "--dry-run", "--record-shadow"],
    );
    assert_eq!(code, 0, "{trial}");
    let id = trial["waiting_pick"]["id"].as_str().unwrap();
    let root = feeder.at("");
    let other = git_at(
        &root,
        &["commit-tree", "HEAD^{tree}", "-m", "unrelated main"],
    );
    let forge = feeder.at("fixture-origin.git");
    git_at(
        &forge,
        &[
            "fetch",
            root.to_str().unwrap(),
            &format!("+{other}:refs/heads/main"),
        ],
    );
    let (code, answer) = feed(&feeder, build.path(), &["--start-pick", id]);
    assert_eq!(code, 0, "{answer}; {}", spawn_diagnostic(&feeder));
    let state = feeder.at(".local/state/plangraph");
    let run = answer["run"]["run_id"].as_str().unwrap();
    let directory = state.join("runs").join(run);
    wait_for_run_end(&directory, &feeder);
    let record = read_json(&directory.join("record.json")).unwrap();
    assert_eq!(record["status"], "failed", "{record}");
    assert!(
        record["reason"]
            .as_str()
            .unwrap()
            .contains("not on refs/heads/main"),
        "{record}"
    );
    assert!(!feeder.at("writer-started-at").exists());
    assert!(!Path::new(record["cwd"].as_str().unwrap()).exists());
    claim_service(&feeder, "return.sock", || {
        state.join("service-returned").is_file()
            && chain_record::read::<chain_record::Admission>(&state, run)
                .is_ok_and(|receipt| receipt.is_some_and(|row| row.common.state == "released"))
            && budget_operations(&feeder)
                .iter()
                .any(|op| op["op"] == "settle")
    });
    let admission = chain_record::read::<chain_record::Admission>(&state, run)
        .unwrap()
        .unwrap();
    assert_eq!(admission.common.state, "released");
    let budget = budget_operations(&feeder);
    assert_eq!(budget[2]["op"], "settle");
    assert_eq!(budget[2]["outcome"], "failure");
    assert_eq!(budget[2]["attempt"], budget[0]["attempt"]);
    assert!(!state.join("held").exists());
}

/// Exercise the recorded start, optionally driving its epoch through real daemon maintenance.
fn check_named_local_start(maintain: bool) {
    let feeder = local_feeder();
    install_forge(&feeder);
    let build = tempfile::tempdir().unwrap();
    let (code, trial) = feed(
        &feeder,
        build.path(),
        &["--live-facts", "--dry-run", "--record-shadow"],
    );
    assert_eq!(code, 0, "{trial}");
    let id = trial["waiting_pick"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{trial}"));
    let saved = feeder.at(&format!("{STATE}/runs/{id}"));
    let input = read_json(&saved.join("pick-input.json")).unwrap();
    let stored = read_json(&saved.join("chain/pick.json")).unwrap();
    let root = feeder.at("");
    let base = git_at(&root, &["rev-parse", "HEAD"]);
    assert_eq!(input["card"]["base_ref"], "refs/heads/main");
    git_at(&root, &["commit", "--allow-empty", "-qm", "main advances"]);
    let advanced = git_at(&root, &["rev-parse", "HEAD"]);
    assert_ne!(advanced, base);
    let forge = feeder.at("fixture-origin.git");
    git_at(
        &root,
        &["push", forge.to_str().unwrap(), "HEAD:refs/heads/main"],
    );
    assert_eq!(stored["items"], json!([{"key":KEY,"revision":EDITED}]));
    assert!(!feeder.at("spawns").exists());

    let args = ["--start-pick", id];
    feeder.write(".config/plangraph/feeder.off", []);
    assert_eq!(
        feed(&feeder, build.path(), &args).1["reason"],
        "kill_switch"
    );
    assert!(!feeder.at("spawns").exists());
    fs::remove_file(feeder.at(".config/plangraph/feeder.off")).unwrap();

    // Give the feeder a different worker login while retaining the service's original login.
    feeder.write("use-other-claim-login", []);
    feeder.write(
        "whoami.json",
        r#"{"name":"fixture-different","role":"worker","projects":["plangraph"]}"#,
    );
    let (code, refused) = feed(&feeder, build.path(), &args);
    assert_eq!(code, 2, "{refused}");
    assert_eq!(
        refused["reason"],
        "The feeder and the local spawner are configured with different Keeper worker logins."
    );
    assert!(!feeder.at(".local/state/plangraph/claims").exists());
    assert!(!feeder.at("spawns").exists());
    fs::remove_file(feeder.at("use-other-claim-login")).unwrap();
    feeder.write(
        "whoami.json",
        r#"{"name":"fixture-coordinator","role":"reader","projects":[]}"#,
    );

    if maintain {
        feeder.write(".local/state/plangraph/wait-for-service-renew", []);
    }
    let (code, answer) = feed(&feeder, build.path(), &args);
    assert_eq!(code, 0, "{answer}; {}", spawn_diagnostic(&feeder));
    assert_eq!(answer["decision"], "started_pick");
    assert_eq!(answer["run"]["pick_id"], id);
    assert_eq!(answer["run"]["computer"], HOST);
    let starts = fs::read_to_string(feeder.at(&format!("{STATE}/starts.jsonl"))).unwrap();
    assert!(
        starts.contains(r#""live_setting_hold":"setting_off""#),
        "{starts}"
    );
    let run = answer["run"]["run_id"].as_str().unwrap();
    let state = feeder.at(".local/state/plangraph");
    let directory = state.join("runs").join(run);
    if maintain {
        claim_service(&feeder, "renew.sock", || {
            state.join("service-renewed").is_file()
        });
    }
    wait_for_run_end(&directory, &feeder);
    let stored = read_json(&saved.join("chain/pick.json")).unwrap();
    let owned = chain_record::read::<chain_record::Pick>(&state, run)
        .unwrap()
        .unwrap();
    assert_eq!(owned.common.batch_id, id);
    assert_eq!(owned.detail.start_given_by, "fixture-coordinator");
    assert_eq!(owned.detail.start_given_by, stored["start_given_by"]);
    assert_eq!(owned.detail.brief_digest, stored["brief_digest"]);
    let request = read_json(&directory.join("native-request.json")).unwrap();
    assert_eq!(request["prompt"], input["brief"]);
    assert_eq!(request["card"]["base_ref"], input["card"]["base_ref"]);
    let steps = read_json(&directory.join("batch-steps-inputs.json")).unwrap();
    assert_eq!(steps["items"], json!([KEY]));
    assert_eq!(steps["base"], base);
    assert_eq!(steps["batch_key"], id);
    let journal = read_json(&directory.join("batch-steps.json")).unwrap();
    assert_eq!(journal["rows"][1]["step"]["type"], "worktree", "{journal}");
    assert_eq!(
        journal["rows"][1]["step"]["result"]["status"], "completed",
        "{journal}"
    );
    assert_eq!(journal["rows"][2]["step"]["type"], "write", "{journal}");
    assert_eq!(
        journal["rows"][2]["step"]["result"]["status"], "completed",
        "{journal}"
    );
    assert_eq!(
        journal["rows"][3]["step"]["type"], "fast_checks",
        "{journal}"
    );
    assert_eq!(
        fs::read_to_string(feeder.at("writer-started-at"))
            .unwrap()
            .trim(),
        base
    );
    let record = read_json(&directory.join("record.json")).unwrap();
    let report = directory.join("reviews/status.txt");
    assert_eq!(record["writer_status_path"], json!(report));
    assert_eq!(request["record"]["writer_status_path"], json!(report));
    assert_eq!(request["card"]["writer_status_path"], json!(report));
    let budget = budget_operations(&feeder);
    let report_digest = format!("{:x}", Sha256::digest(report.to_str().unwrap().as_bytes()));
    assert_eq!(budget[1]["status"], report_digest);
    assert_eq!(
        fs::read_to_string(report).unwrap(),
        "DONE plangraph:AAA-1 fixture\n"
    );
    let worktree = Path::new(record["cwd"].as_str().unwrap());
    assert_eq!(git_at(worktree, &["rev-parse", "HEAD^"]), base);
    let page = lifecycle::page(&state, 0).unwrap();
    assert!(
        page["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["run_id"] == run && row["supervisor_started"] == true),
        "{page}"
    );

    if maintain {
        claim_service(&feeder, "return.sock", || {
            state.join("service-returned").is_file()
        });
        assert!(!state.join("held").exists());
    }
    let (code, refused) = feed(&feeder, build.path(), &args);
    assert_eq!(code, 2, "{refused}");
    assert_eq!(refused["reason"], "This pick has already started.");
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
    assert_eq!(fs::read_to_string(state.join("claims")).unwrap(), "claim\n");
    assert!(!feeder.at("ssh-called").exists());
}
