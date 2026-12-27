/// Review-fix inventory follows the writer history when it merges an integration branch.
#[test]
fn review_regression_fix_inventory_excludes_integrated_commits() {
    let directory = tempfile::tempdir().unwrap();
    let (mut host, _, cwd) = super::sandbox_tests::fixture_host(&directory);
    let git = |args: &[&str]| {
        let result = pg_worker_core::git_test_support::command(&cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    let commit = |message| {
        git(&["commit", "--allow-empty", "-qm", message]);
        git(&["rev-parse", "HEAD"])
    };
    let base = git(&["rev-parse", "HEAD"]);
    git(&["switch", "-qc", "writer"]);
    let previous = commit("reviewed writer commit");
    let fix = commit("writer fix");
    git(&["switch", "-qc", "alpha", &base]);
    let integrated = commit("integrated work from another writer");
    git(&["switch", "-q", "writer"]);
    git(&["merge", "-q", "--no-ff", "-m", "Merge alpha", "alpha"]);
    let head = commit("another writer fix");
    let prompt = host
        .review_prompt(
            (&base, &previous),
            &head,
            Some((&previous, "previous review")),
            &["openai".into()],
            "Fixture brief",
            "Fixture skill",
        )
        .unwrap();
    assert!(prompt.contains(&format!("- {fix}\n- {head}\n")), "{prompt}");
    assert!(!prompt.contains(&integrated), "{prompt}");
}

/// The relaunch merge validates at the head gate while the first item stays skipped.
#[test]
fn relaunch_refresh_preserves_the_first_skipped_item() {
    use super::{Driver, Host};
    use pg_worker_core::git_test_support;
    use serde_json::json;

    const FIXTURE: &str = "PG_TEST_SKIP_REFRESH_LOG";
    if std::env::var_os(FIXTURE).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let name = std::thread::current();
        for merge_log in ["false", "true"] {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            git_test_support::configure(&mut command, dir.path());
            let result = command
                .args(["--exact", name.name().unwrap(), "--nocapture"])
                .env(FIXTURE, merge_log)
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "merge.log")
                .env("GIT_CONFIG_VALUE_0", merge_log)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "merge.log={merge_log}\n{}\n{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
        }
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let (mut host, repo, _) = super::sandbox_tests::fixture_host(&dir);
    host.brief = "### demo:FIRST | Skipped\n### demo:SECOND | Finished".into();
    std::fs::create_dir_all(host.record_path.parent().unwrap()).unwrap();
    let git = |host: &Host, args: &[&str]| host.git(args).unwrap();
    let base = git(&host, &["rev-parse", "HEAD"]);
    git(&host, &["remote", "add", "origin", repo.to_str().unwrap()]);
    git(
        &host,
        &[
            "commit",
            "--allow-empty",
            "-qm",
            "Finish second\n\nSKIPPED demo:FIRST waiting for input\n\nPlan-Item: demo:SECOND",
        ],
    );
    let before_relaunch = git(&host, &["rev-parse", "HEAD"]);
    for args in [
        &["switch", "-qC", "main", &base][..],
        &["commit", "--allow-empty", "-qm", "Upstream change"][..],
    ] {
        let result = git_test_support::command(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    }
    host.refresh_base().unwrap();
    git(&host, &["config", "trailer.separators", "="]);
    let head = git(&host, &["rev-parse", "HEAD"]);
    assert_eq!(git(&host, &["rev-parse", "HEAD^1"]), before_relaunch);
    let prompt = host
        .review_prompt((&base, &base), &head, None, &[], "Fixture brief", "")
        .unwrap();
    let ledger = host
        .ledger_row(&json!({"resume_from":{"head":before_relaunch},
        "base_sha":base, "final_head":head, "item_key":"demo:FIRST", "exit_code":0}))
        .unwrap();
    let trailer = git(
        &host,
        &[
            "-c",
            pg_worker_core::writer_publish::TRAILER_SEPARATOR_CONFIG,
            "show",
            "-s",
            "--format=%(trailers:key=Plan-Item,valueonly)",
            "HEAD",
        ],
    );
    assert_eq!(
        (
            prompt.contains("SKIPPED demo:FIRST waiting for input"),
            &ledger["items_done"],
            trailer.as_str()
        ),
        (true, &json!(0), "demo:FIRST")
    );
    let finished = host
        .ledger_row(&json!({"base_sha":base, "final_head":head,
            "item_key":"demo:SECOND", "exit_code":0}))
        .unwrap();
    assert_eq!(finished["items_done"], 1);
    // The gate reads the separators Git is configured with, so only the readers above ignore them.
    git(&host, &["config", "--unset", "trailer.separators"]);
    pg_spawnd::head_gate::run(&pg_spawnd::head_gate::Gate {
        cwd: &host.cwd,
        base: &base,
        head: &head,
        keys: &["demo:FIRST".into(), "demo:SECOND".into()],
        words: None,
    })
    .unwrap();
}
