use super::*;

/// An unchanged checkout remote can name the former forge repository.
#[test]
fn telemetry_setup_resolves_the_former_origin() {
    let fixture = telemetry_fixture();
    let checkout = fixture.home.join("code/plangraph");
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(&checkout)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["init", "--quiet", "--initial-branch=main"]);
    git(&["commit", "--quiet", "--allow-empty", "-m", "fixture base"]);
    let former = "https://github.com/Former/Repo.git";
    git(&["remote", "add", "origin", former]);
    std::os::unix::fs::symlink(
        std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|path| path.join("git"))
            .find(|path| path.is_file())
            .unwrap(),
        fixture.bin.join("fixture-git"),
    )
    .unwrap();
    pg_worker_core::executable_test_support::write_executable(
        fixture.bin.join("git"),
        "#!/bin/sh\nexec \"${0%/*}/fixture-git\" \"$@\"\n",
    );
    let before = snapshot(&fixture.home);
    let check = fixture.run(&["check", "--component", "telemetry"], None, 1);
    row(&check, "telemetry PLANGRAPH_THROUGHPUT_REPO renamed");
    assert_eq!(snapshot(&fixture.home), before);
    let apply = fixture.run(&["apply", "--component", "telemetry"], None, 0);
    row(
        &apply,
        "telemetry PLANGRAPH_THROUGHPUT_REPO repaired-rename",
    );
    let env = fs::read_to_string(fixture.home.join(".config/plangraph/throughput.env")).unwrap();
    assert!(env.contains("PLANGRAPH_THROUGHPUT_REPO=\"Fixture/Repo\""));
    assert!(env.contains("PLANGRAPH_THROUGHPUT_FORMER_REPO=\"Former/Repo\""));
    let check = fixture.run(&["check", "--component", "telemetry"], None, 0);
    row(&check, "telemetry PLANGRAPH_THROUGHPUT_REPO ok");
    assert_eq!(git(&["remote", "get-url", "origin"]).trim(), former);
    tick_migrates(&fixture, &checkout);
}

/// An unavailable forge leaves the settings files intact, even if origin agrees.
#[test]
fn telemetry_setup_leaves_settings_when_the_forge_is_unavailable() {
    let fixture = telemetry_fixture();
    pg_worker_core::executable_test_support::write_executable(
        fixture.bin.join("git"),
        "#!/bin/sh\nprintf '%s\\n' https://github.com/Former/Repo.git\n",
    );
    pg_worker_core::executable_test_support::write_executable(
        fixture.bin.join("gh"),
        "#!/bin/sh\nexit 1\n",
    );
    let config = fixture.home.join(".config/plangraph");
    let before = snapshot(&config);
    let apply = fixture.run(&["apply", "--component", "telemetry"], None, 1);
    row(
        &apply,
        "telemetry PLANGRAPH_THROUGHPUT_REPO not-checked-forge-access",
    );
    assert_eq!(snapshot(&config), before);
}

/// Reload the installed environment into the public tick and verify the moved row.
fn tick_migrates(fixture: &Fixture, checkout: &std::path::Path) {
    let data = fixture.home.join(".local/share/plangraph");
    fs::create_dir_all(&data).unwrap();
    let db = rusqlite::Connection::open(data.join("landing-telemetry.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TABLE landing(repo,landed_sha,train,parts,build_started_at,landed_at,PRIMARY KEY(repo,landed_sha));
         INSERT INTO landing VALUES('Former/Repo','fixture','fixture','[]',NULL,NULL);",
    ).unwrap();
    let keeper = data.join("plan.snapshot.json");
    fs::write(&keeper, r#"{"items":[]}"#).unwrap();
    let refresh = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(checkout)
        .env_clear()
        .env("HOME", &fixture.home)
        .env("PATH", &fixture.bin)
        .env("PLANGRAPH_THROUGHPUT_REPO", "Fixture/Repo")
        .env("PLANGRAPH_THROUGHPUT_FORMER_REPO", "Former/Repo")
        .args(["throughput", "tick", "Fixture/Repo", "fixture", "main"])
        .arg(keeper)
        .output()
        .unwrap();
    assert!(refresh.status.success(), "{refresh:?}");
    let moved: String = db
        .query_row("SELECT repo FROM landing", [], |row| row.get(0))
        .unwrap();
    assert_eq!(moved, "fixture/repo");
}

/// A verified checkout identity alone does not authorize changing a different configured repository.
#[test]
fn telemetry_setup_leaves_settings_when_the_former_name_lookup_fails() {
    let fixture = telemetry_fixture();
    pg_worker_core::executable_test_support::write_executable(
        fixture.bin.join("gh"),
        r#"#!/bin/sh
IFS= read -r request || :
case "$request" in
  *Former*) exit 1 ;;
  *) printf '%s\n' '{"data":{"repository":{"nameWithOwner":"Fixture/Repo"}}}' ;;
esac
"#,
    );
    let config = fixture.home.join(".config/plangraph");
    let before = snapshot(&config);
    let apply = fixture.run(&["apply", "--component", "telemetry"], None, 1);
    row(
        &apply,
        "telemetry PLANGRAPH_THROUGHPUT_REPO not-checked-forge-access",
    );
    assert_eq!(snapshot(&config), before);
}
