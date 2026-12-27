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

/// An unavailable forge preserves the repository and fills the independent settings.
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
    let before = fs::read_to_string(config.join("throughput.env")).unwrap();
    let apply = fixture.run(&["apply", "--component", "telemetry"], None, 1);
    row(
        &apply,
        "telemetry PLANGRAPH_THROUGHPUT_REPO not-checked-forge-access",
    );
    assert!(!apply
        .lines()
        .any(|line| line == "telemetry PLANGRAPH_THROUGHPUT_REPO ok"));
    let after = fs::read_to_string(config.join("throughput.env")).unwrap();
    assert_eq!(
        after
            .lines()
            .find(|row| row.starts_with("PLANGRAPH_THROUGHPUT_REPO=")),
        before
            .lines()
            .find(|row| row.starts_with("PLANGRAPH_THROUGHPUT_REPO=")),
    );
    assert!(!after.contains("PLANGRAPH_THROUGHPUT_FORMER_REPO="));
    row(&apply, "telemetry PLANGRAPH_THROUGHPUT_RUNS added");
    row(&apply, "telemetry PLANGRAPH_WEEKLY_EVIDENCE_DIR added");
    assert!(config.join("five-numbers.env").is_file());
}

/// A failed forge lookup still exposes duplicate local repository assignments.
#[test]
fn telemetry_setup_reports_duplicate_repo_during_forge_outage() {
    let fixture = telemetry_fixture();
    pg_worker_core::executable_test_support::write_executable(
        fixture.bin.join("gh"),
        "#!/bin/sh\nexit 1\n",
    );
    let path = fixture.home.join(".config/plangraph/throughput.env");
    let before = "PLANGRAPH_THROUGHPUT_REPO=Former/Repo\nPLANGRAPH_THROUGHPUT_REPO=Fixture/Repo\n";
    fs::write(&path, before).unwrap();
    let apply = fixture.run(&["apply", "--component", "telemetry"], None, 2);
    row(&apply, "telemetry throughput.env duplicate-setting");
    row(&apply, "telemetry PLANGRAPH_WEEKLY_EVIDENCE_DIR added");
    assert_eq!(fs::read_to_string(path).unwrap(), before);
}

/// Reload the installed settings and verify the moved landing and former-name session usage.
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
    let inventory = fixture
        .home
        .join(pg_worker_core::resource_history::harness::INVENTORY);
    fs::create_dir_all(inventory.parent().unwrap()).unwrap();
    let at = chrono::Utc::now().timestamp() - 7200;
    let repository =
        pg_worker_core::resource_history::harness::repository_tag("github.com", "Former/Repo")
            .unwrap();
    fs::write(&inventory, json!({"hosts":[{"host":"sample-node","readable":true,"harness_sessions":{
        "complete":true,"records":[{
            "id":"0123456701234567","repository":repository,"role":"implement",
            "started":at-200,"last":at,"ended":at,
            "tokens":{"input":3,"cached_input":0,"cache_creation":0,"output":2,"reasoning":0,"total":5}
        }]
    }}]}).to_string()).unwrap();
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
    let totals: (f64, i64) = db
        .query_row(
            "SELECT tokens,samples FROM throughput_harness_daily WHERE repo='fixture/repo'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(totals, (5.0, 1));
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
    let before = fs::read_to_string(config.join("throughput.env")).unwrap();
    let apply = fixture.run(&["apply", "--component", "telemetry"], None, 1);
    row(
        &apply,
        "telemetry PLANGRAPH_THROUGHPUT_REPO not-checked-forge-access",
    );
    let after = fs::read_to_string(config.join("throughput.env")).unwrap();
    assert_eq!(
        after
            .lines()
            .find(|row| row.starts_with("PLANGRAPH_THROUGHPUT_REPO=")),
        before
            .lines()
            .find(|row| row.starts_with("PLANGRAPH_THROUGHPUT_REPO=")),
    );
    row(&apply, "telemetry PLANGRAPH_THROUGHPUT_RUNS added");
    row(&apply, "telemetry PLANGRAPH_WEEKLY_EVIDENCE_DIR added");
    assert!(config.join("five-numbers.env").is_file());
}

/// Both environment installers can complete the local settings during a forge outage.
#[test]
fn telemetry_installers_fill_local_settings_during_a_forge_outage() {
    for family in ["throughput", "five-numbers"] {
        let fixture = telemetry_fixture();
        pg_worker_core::executable_test_support::write_executable(
            fixture.bin.join("gh"),
            "#!/bin/sh\nexit 1\n",
        );
        let output = install_env(&fixture, family);
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains("PLANGRAPH_THROUGHPUT_REPO not-checked-forge-access"));
        let config = fixture.home.join(".config/plangraph");
        let throughput = fs::read_to_string(config.join("throughput.env")).unwrap();
        assert!(throughput.contains("PLANGRAPH_THROUGHPUT_REPO=Former/Repo"));
        assert!(throughput.contains("PLANGRAPH_THROUGHPUT_RUNS="));
        if family == "five-numbers" {
            assert!(config.join("five-numbers.env").is_file());
        }
    }
}

/// A forge outage leaves both installers blocked until a repository is saved.
#[test]
fn telemetry_installers_require_a_saved_repository_during_a_forge_outage() {
    for family in ["five-numbers", "throughput"] {
        let fixture = telemetry_fixture();
        let config = fixture.home.join(".config/plangraph");
        let path = config.join("throughput.env");
        fs::remove_file(&path).unwrap();
        pg_worker_core::executable_test_support::write_executable(
            fixture.bin.join("gh"),
            "#!/bin/sh\nexit 1\n",
        );
        for _ in 0..2 {
            let output = install_env(&fixture, family);
            assert_eq!(output.status.code(), Some(1), "{family}: {output:?}");
            let stderr = String::from_utf8(output.stderr).unwrap();
            assert!(
                stderr.contains("PLANGRAPH_THROUGHPUT_REPO missing-not-checked"),
                "{stderr}"
            );
            let settings = fs::read_to_string(&path).unwrap();
            assert!(!settings.contains("PLANGRAPH_THROUGHPUT_REPO="));
            for key in [
                "PLANGRAPH_THROUGHPUT_PROJECT=",
                "PLANGRAPH_THROUGHPUT_SNAPSHOT=",
                "PLANGRAPH_THROUGHPUT_RUNS=",
            ] {
                assert!(settings.contains(key), "{key}: {settings}");
            }
            if family == "five-numbers" {
                assert!(settings.contains("QUOTA_SNAPSHOT_DB="));
                assert!(settings.contains("PLANGRAPH_THROUGHPUT_QUOTA="));
                assert!(config.join("five-numbers.env").is_file());
            }
        }
    }
}

/// A reachable forge's NOT_FOUND answer cannot verify the saved name.
#[test]
fn telemetry_installer_rejects_a_saved_repository_the_forge_cannot_find() {
    let fixture = telemetry_fixture();
    pg_worker_core::executable_test_support::write_executable(
        fixture.bin.join("gh"),
        r#"#!/bin/sh
IFS= read -r request || :
case "$request" in
  *Former*) printf '%s\n' '{"data":{"repository":null},"errors":[{"type":"NOT_FOUND"}]}'; exit 1 ;;
  *) printf '%s\n' '{"data":{"repository":{"nameWithOwner":"Fixture/Repo"}}}' ;;
esac
"#,
    );
    for family in ["five-numbers", "throughput"] {
        let output = install_env(&fixture, family);
        assert_eq!(output.status.code(), Some(1), "{family}: {output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains("PLANGRAPH_THROUGHPUT_REPO origin-mismatch-without-verified-redirect"),
            "{stderr}"
        );
        let settings =
            fs::read_to_string(fixture.home.join(".config/plangraph/throughput.env")).unwrap();
        assert!(settings.contains("PLANGRAPH_THROUGHPUT_REPO=Former/Repo"));
    }
}

/// Local checkout origins can supply a repository without invoking the forge.
#[test]
fn telemetry_installers_skip_forge_for_local_origins() {
    for origin in [
        "/fixture/local/Repo.git",
        "../local/Repo.git",
        "file:///fixture/local/Repo.git",
    ] {
        let fixture = telemetry_fixture();
        let path = fixture.home.join(".config/plangraph/throughput.env");
        fs::remove_file(&path).unwrap();
        pg_worker_core::executable_test_support::write_executable(
            fixture.bin.join("git"),
            format!("#!/bin/sh\nprintf '%s\\n' {origin}\n"),
        );
        pg_worker_core::executable_test_support::write_executable(
            fixture.bin.join("gh"),
            "#!/bin/sh\n: > \"${0%/*}/forge-called\"\nexit 1\n",
        );
        for family in ["throughput", "five-numbers"] {
            let output = install_env(&fixture, family);
            assert!(output.status.success(), "{family}: {output:?}");
            assert!(!fixture.bin.join("forge-called").exists());
            let settings = fs::read_to_string(&path).unwrap();
            assert!(
                settings.contains("PLANGRAPH_THROUGHPUT_REPO=\"local/Repo\""),
                "{settings}"
            );
        }
    }
}

/// Fresh throughput settings use the current forge name of a former remote origin.
#[test]
fn telemetry_throughput_installer_resolves_a_former_origin_for_a_new_file() {
    let fixture = telemetry_fixture();
    let path = fixture.home.join(".config/plangraph/throughput.env");
    fs::remove_file(&path).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        fixture.bin.join("git"),
        "#!/bin/sh\nprintf '%s\\n' https://github.com/Former/Repo.git\n",
    );
    pg_worker_core::executable_test_support::write_executable(
        fixture.bin.join("gh"),
        r#"#!/bin/sh
IFS= read -r request || :
case "$request" in
  *Former*Repo*) printf '%s\n' '{"data":{"repository":{"nameWithOwner":"Fixture/Repo"}}}' ;;
  *) exit 1 ;;
esac
"#,
    );
    let output = install_env(&fixture, "throughput");
    assert!(output.status.success(), "{output:?}");
    let settings = fs::read_to_string(path).unwrap();
    assert!(
        settings.contains("PLANGRAPH_THROUGHPUT_REPO=\"Fixture/Repo\""),
        "{settings}"
    );
}

/// Invoke the same environment installer that the deploy path uses.
fn install_env(fixture: &Fixture, family: &str) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_host-sync"))
        .env_clear()
        .env("HOME", &fixture.home)
        .env("PATH", &fixture.bin)
        .args(["--install-env", family])
        .output()
        .unwrap()
}
