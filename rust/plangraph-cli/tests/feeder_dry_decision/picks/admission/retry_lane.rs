use super::*;
use pg_worker_core::{
    fast_check_stamp::{publish, receipt_ref_for, reserve_lane, Check},
    git_test_support,
};
use std::path::Path;

/// Run Git only in a fixture checkout or its bare origin.
fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_test_support::command(repo).args(args).output().unwrap();
    if output.status.success() {
        Ok(String::from_utf8(output.stdout).unwrap().trim().to_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).into_owned())
    }
}

/// Exercise the production reservation as the launch transport handles the dispatched card.
#[test]
fn reserve_dispatched_pick_lane() {
    let Some(repo) = std::env::var_os("PICK_RESERVATION_REPO") else {
        return;
    };
    let repo = Path::new(&repo);
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let card: Value =
        serde_json::from_slice(&fs::read(home.join("card-at-spawn")).unwrap()).unwrap();
    let base = card["batch_steps"]["base"].as_str().unwrap();
    let branch = card["push_ref"].as_str().unwrap();
    publish(
        repo,
        base,
        &[Check {
            label: "fixture".into(),
            rc: 0,
            seconds: 0.0,
        }],
    )
    .unwrap();
    let result = reserve_lane(repo, base, branch, None, || Ok(()), |args| git(repo, args));
    fs::write(
        home.join("reservation-result"),
        serde_json::to_vec(&result).unwrap(),
    )
    .unwrap();
}

/// A failed pick keeps its reservation while a separately authorized pick starts on a fresh ref.
#[test]
fn a_second_named_pick_reserves_its_own_lane() {
    let feeder = trial_feeder();
    let temp = tempfile::tempdir().unwrap();
    let origin = temp.path().join("origin.git");
    let writer = temp.path().join("writer");
    git(
        temp.path(),
        &["init", "--bare", "-q", origin.to_str().unwrap()],
    )
    .unwrap();
    git(
        temp.path(),
        &[
            "clone",
            "-q",
            feeder.at("").to_str().unwrap(),
            writer.to_str().unwrap(),
        ],
    )
    .unwrap();
    git(
        &writer,
        &["remote", "set-url", "origin", origin.to_str().unwrap()],
    )
    .unwrap();
    feeder.write(
        ".config/plangraph/feeder-live.toml",
        "live = false\nstarts_per_hour = 2\nwriters = 1\nprojects = [\"plangraph\"]\n",
    );
    fake_launcher(
        &feeder,
        r#""$PICK_RESERVATION_TEST" --exact picks::admission::retry_lane::reserve_dispatched_pick_lane > "$HOME/reservation-log" 2>&1
exit 1"#,
    );
    let start = |id| {
        let output = start_pick_command(&feeder, id)
            .env("PICK_RESERVATION_TEST", std::env::current_exe().unwrap())
            .env("PICK_RESERVATION_REPO", &writer)
            .output()
            .unwrap();
        let row: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(row["reason"], "pick_launch_outcome_unknown", "{row}");
        let result: Result<(), String> =
            serde_json::from_slice(&fs::read(feeder.at("reservation-result")).unwrap()).unwrap();
        result.expect("the dispatched pick reserves its lane");
        let card: Value =
            serde_json::from_slice(&fs::read(feeder.at("card-at-spawn")).unwrap()).unwrap();
        card["push_ref"].as_str().unwrap().to_owned()
    };

    let first = pending(&feeder);
    let old_branch = start(&first);
    let old_tip = git(&origin, &["rev-parse", &old_branch]).unwrap();
    let old_receipt = receipt_ref_for(&old_branch);
    let old_receipt_tip = git(&origin, &["rev-parse", &old_receipt]).unwrap();
    let mut ended = owner_row(&feeder, &first, "run-first", HOST);
    ended["status"] = json!("failed");
    ended["ended"] = json!(1);
    ended["chain"]["admission.json"]["state"] = json!("released");
    ended["chain"]["admission.json"]["reason"] = json!("claim returned");
    write_owner_run(&feeder, &ended);
    owner_page(&feeder, &[ended]);

    let second = pending(&feeder);
    assert_ne!(first, second);
    fs::remove_file(feeder.at("reservation-result")).unwrap();
    let new_branch = start(&second);
    let started = owner_row(&feeder, &second, "run-second", HOST);
    write_owner_run(&feeder, &started);
    owner_page(&feeder, &[started]);
    feeder.write(
        "show-plangraph:AAA-1",
        r#"{"key":"plangraph:AAA-1","state":"claimed","claimed_by":"fixture","epoch":11,"lease_until":"2099-01-01T00:00:00Z"}"#,
    );
    for _ in 0..2 {
        let (code, row) = start_pick(&feeder, &second);
        assert_eq!(code, 0, "{row}");
        assert_eq!(row["run"]["run_id"], "run-second", "{row}");
    }
    for (id, branch) in [
        (&first, old_branch.as_str()),
        (&second, new_branch.as_str()),
    ] {
        let name = format!("feeder-aaa-1-{}", &id[4..12]);
        assert_eq!(branch, format!("refs/heads/lane/{name}"));
        let input = fs::read(feeder.at(&format!("{STATE}/runs/{id}/pick-input.json"))).unwrap();
        let input: Value = serde_json::from_slice(&input).unwrap();
        let brief = pg_worker_core::writer_batch_input::decode(input["brief"].as_str().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(brief.run.name, name);
    }
    assert_eq!(git(&origin, &["rev-parse", &new_branch]).unwrap(), old_tip);
    assert_eq!(git(&origin, &["rev-parse", &old_branch]).unwrap(), old_tip);
    assert_eq!(
        git(&origin, &["rev-parse", &old_receipt]).unwrap(),
        old_receipt_tip
    );
    assert_eq!(
        fs::read_to_string(feeder.at("spawns")).unwrap(),
        "spawn\nspawn\n"
    );
}
