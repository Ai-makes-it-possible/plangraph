//! Protection policy and bounded probe fixtures for automatic cleanup.
use super::*;
use std::process::{Command, Output};

/// Require the exact child to run a fixture and expose any failure.
pub(super) fn assert_child(output: Output) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed;"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A source cleanup must still be authorized after its last process inspection.
#[test]
fn hand_writer_rechecks_publication_and_pr_at_unlink() {
    for (name, reason) in [
        ("reopened", "open PR"),
        ("remote-ref", "unpushed commits"),
        ("local-tag", "unpushed commits"),
    ] {
        let fixture = Fixture::new();
        let clone = fixture.clone(name);
        let probes = std::cell::Cell::new(0);
        let cleanup = Cleanup {
            state: &fixture.state,
            guards: Guards::default(),
            units: vec![],
            refresh_guards: None,
            end: Instant::now() + Duration::from_secs(30),
            cargo_inventory: None,
            in_use: &|path, _| {
                assert_eq!(path, clone);
                probes.set(probes.get() + 1);
                if probes.get() == 2 {
                    if name == "remote-ref" {
                        git(path, &["push", "origin", "--delete", "topic-remote-ref"]);
                    } else if name == "local-tag" {
                        git(path, &["switch", "--detach"]);
                        git(path, &["commit", "--allow-empty", "-m", "local commit"]);
                        git(path, &["tag", "local-only"]);
                        git(path, &["switch", "topic-local-tag"]);
                    }
                }
                Ok(false)
            },
        };
        let mut report = Report::default();
        fixture.inspect(
            &cleanup,
            Mode::ClonesAndTargets,
            &|_, _, _| {
                let mut rows = closed();
                if name == "reopened" && probes.get() >= 2 {
                    rows[0].state = "OPEN".into();
                }
                Ok(rows)
            },
            &mut report,
        );
        assert_eq!(probes.get(), 2);
        assert!(clone.exists(), "{name}: {report:?}");
        kept(&report, &clone, reason);
    }
}

/// Exact project names protect directories without mistaking an artifact for a project.
#[test]
fn hand_writer_keeps_configured_projects_nested_under_a_candidate() {
    const CHILD: &str = "PG_TEST_HAND_WRITER_SITE_PROTECTION";
    if env::var_os(CHILD).is_none() {
        let config_home = tempfile::tempdir().unwrap();
        let site = config_home.path().join("plangraph");
        fs::create_dir(&site).unwrap();
        fs::write(site.join("cargo-target-cap-gb"), "1").unwrap();
        fs::write(
            site.join("protected-projects.json"),
            br#"["fixture-project"]"#,
        )
        .unwrap();
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "automatic_reap::tests::authority_cases::hand_writer_keeps_configured_projects_nested_under_a_candidate",
            ])
            .env(CHILD, "1")
            .env("XDG_CONFIG_HOME", config_home.path())
            .env("PLANGRAPH_HAND_WRITER_APPLY", "1")
            .output()
            .unwrap();
        assert_child(output);
        return;
    }
    let fixture = Fixture::new();
    let source = fixture.clone("one");
    let cached = fixture.clone("two");
    let artifacts = fixture.clone("three");
    let nested = source.join("nested/fixture-project");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("data"), "keep").unwrap();
    git(&source, &["add", "."]);
    git(&source, &["commit", "-m", "keep nested project"]);
    git(&source, &["push", "origin", "HEAD"]);
    let target = cache(&cached);
    fs::create_dir(target.join("fixture-project")).unwrap();
    let artifact_target = cache(&artifacts);
    fs::write(artifact_target.join("fixture-project"), "compiled binary").unwrap();
    let cleanup = fixture.cleanup(&|_, _| Ok(false));
    let mut report = Report::default();
    // The fixtures' origins are local paths, which the production entry point leaves alone.
    let site = PathBuf::from(env::var_os("XDG_CONFIG_HOME").unwrap());
    hand_writer::Pass {
        cleanup: &cleanup,
        pulls: &|_, _, _| Ok(closed()),
        config: Some(&site.join("plangraph/protected-projects.json")),
        apply: true,
        allow_local_origins: true,
        now: aged(),
    }
    .inspect(&fixture.roots, Mode::ClonesAndTargets, &mut report);
    assert!(report.error.is_none(), "{report:?}");
    for path in [&source, &target] {
        assert!(path.exists(), "{report:?}");
        kept(&report, path, "protected project");
    }
    assert!(!artifact_target.exists(), "{report:?}");
}

/// Expected root refusals keep the path without raising a safety-authority alert.
#[test]
fn hand_writer_expected_root_skips_are_nonfatal() {
    let fixture = Fixture::new();
    let missing = fixture.tmp.path().join("missing");
    let protected = fixture.tmp.path().join("basic-analysis");
    fs::create_dir(&protected).unwrap();
    let cleanup = fixture.cleanup(&|_, _| panic!("must skip before probing processes"));
    let mut report = Report::default();
    cleanup.hand_writers(
        &[missing.clone(), protected.clone()],
        Mode::ClonesAndTargets,
        &|_, _, _| panic!("must skip before probing PRs"),
        &mut report,
    );
    assert!(
        report
            .skipped
            .iter()
            .any(|row| row.starts_with(&format!("{}: ", missing.display()))),
        "{report:?}"
    );
    kept(&report, &protected, "protected project");
    let expired = Cleanup {
        end: Instant::now(),
        ..cleanup
    };
    expired.hand_writers(
        &fixture.roots,
        Mode::ClonesAndTargets,
        &|_, _, _| panic!("must skip before probing PRs"),
        &mut report,
    );
    kept(&report, &fixture.roots[0], "cleanup budget exhausted");
    assert!(report.error.is_none(), "{report:?}");
}

/// A reopened pull at the final process check also vetoes cache-only reclamation.
#[test]
fn hand_writer_targets_only_checks_pr_at_unlink() {
    let fixture = Fixture::new();
    let clone = fixture.clone("one");
    let target = cache(&clone);
    let reopened = std::cell::Cell::new(false);
    let in_use = |path: &Path, _| {
        assert_eq!(path, target);
        reopened.set(true);
        Ok(false)
    };
    let cleanup = fixture.cleanup(&in_use);
    let mut report = Report::default();
    fixture.inspect(
        &cleanup,
        Mode::TargetsOnly,
        &|_, _, _| {
            let mut rows = closed();
            if reopened.get() {
                rows[0].state = "OPEN".into();
            }
            Ok(rows)
        },
        &mut report,
    );
    assert!(target.exists(), "{report:?}");
    kept(&report, &target, "open PR");
}

/// An empty checkout must not take a PR query from a cache-bearing checkout.
#[test]
fn hand_writer_targets_only_queries_initial_and_unlink_and_skips_targetless_clones() {
    let fixture = Fixture::new();
    let empty = fixture.clone("one");
    let cached = fixture.clone("two");
    let target = cache(&cached);
    let calls = std::cell::RefCell::new(Vec::new());
    let cleanup = fixture.cleanup(&|_, _| Ok(false));
    let mut report = Report::default();
    fixture.inspect(
        &cleanup,
        Mode::TargetsOnly,
        &|path, _, _| {
            calls.borrow_mut().push(path.to_path_buf());
            Ok(closed())
        },
        &mut report,
    );
    assert_eq!(calls.into_inner(), [cached.clone(), cached.clone()]);
    assert!(
        empty.exists() && cached.exists() && !target.exists(),
        "{report:?}"
    );
}

/// The cache path cannot even inspect processes if the pull reader has no authority.
#[test]
fn hand_writer_gate_pr_refuses_error_and_empty_before_processes() {
    for empty in [false, true] {
        let fixture = Fixture::new();
        let clone = fixture.clone("one");
        let target = cache(&clone);
        let probes = std::cell::Cell::new(0);
        let in_use = |_: &Path, _| {
            probes.set(probes.get() + 1);
            Ok(false)
        };
        let cleanup = fixture.cleanup(&in_use);
        let mut report = Report::default();
        fixture.inspect(
            &cleanup,
            Mode::TargetsOnly,
            &|_, _, _| {
                if empty {
                    Ok(vec![])
                } else {
                    Err(io::Error::other("pull reader failed"))
                }
            },
            &mut report,
        );
        assert!(target.exists(), "{report:?}");
        assert_eq!(probes.get(), 0, "{report:?}");
        kept(
            &report,
            &clone,
            if empty {
                "no merged or closed PR"
            } else {
                "PR lookup unavailable"
            },
        );
    }
}

/// A cache needs readable and clean source status, including non-cache ignored files.
#[test]
fn hand_writer_gate_clean_refuses_bad_index_and_local_files() {
    for name in [
        "untracked",
        "bad-index",
        "ignored",
        "assume-unchanged",
        "skip-worktree",
    ] {
        let fixture = Fixture::new();
        let clone = fixture.clone(name);
        let target = cache(&clone);
        match name {
            "bad-index" => fs::write(clone.join(".git/index"), "unreadable index").unwrap(),
            "untracked" => fs::write(clone.join("local"), "untracked source").unwrap(),
            "ignored" => {
                fs::write(clone.join(".git/info/exclude"), "local\n").unwrap();
                fs::write(clone.join("local"), "ignored source").unwrap();
            }
            flag => {
                git(&clone, &["update-index", &format!("--{flag}"), "source"]);
                fs::write(clone.join("source"), "hidden local changes").unwrap();
            }
        }
        let report = fixture.reap(Mode::TargetsOnly, None);
        assert!(target.exists(), "{name}: {report:?}");
        kept(
            &report,
            &target,
            if name == "bad-index" {
                "status_unreadable"
            } else {
                "dirty checkout"
            },
        );
    }
}

/// Empty or unreadable origin advertisements keep caches as well as source.
#[test]
fn hand_writer_gate_publication_refuses_error_and_empty() {
    for empty in [false, true] {
        let fixture = Fixture::new();
        let clone = fixture.clone("one");
        let target = cache(&clone);
        let remote = fixture.tmp.path().join("new-origin");
        if empty {
            fs::create_dir(&remote).unwrap();
            git(&remote, &["init", "--bare"]);
        }
        git(
            &clone,
            &["remote", "set-url", "origin", remote.to_str().unwrap()],
        );
        let report = fixture.reap(Mode::TargetsOnly, None);
        assert!(target.exists(), "{report:?}");
        kept(
            &report,
            &target,
            if empty {
                "no advertised origin refs"
            } else {
                "remote publication unavailable"
            },
        );
    }
}

/// Missing and malformed site project lists fail closed after the PR check.
#[test]
fn hand_writer_gate_protection_refuses_error_and_empty() {
    for evidence in [None, Some(""), Some("invalid")] {
        let fixture = Fixture::new();
        if let Some(contents) = evidence {
            fs::write(&fixture.config, contents).unwrap();
        } else {
            fs::remove_file(&fixture.config).unwrap();
        }
        let target = cache(&fixture.clone("one"));
        let report = fixture.reap(Mode::TargetsOnly, None);
        assert!(target.exists(), "{report:?}");
        kept(&report, &target, "project protection unavailable");
        assert!(report.error.is_some(), "{report:?}");
    }
}

/// Empty inventories are refused and writer output requires complete owner evidence.
#[test]
fn hand_writer_gate_refuses_empty_inventory_and_accepts_partial_replies() {
    const CHILD: &str = "PG_TEST_HAND_WRITER_PROCESS_ERRORS";
    if env::var_os(CHILD).is_none() {
        let temp = tempfile::tempdir().unwrap();
        let reader = temp.path().join("reader");
        for case in [
            "error",
            "empty",
            "empty-explicit",
            "writer-empty-complete",
            "partial",
            "partial-incomplete",
            "writer-partial",
            "writer-complete",
            "malformed",
            "unreadable",
        ] {
            let mut reply = serde_json::json!({
                "version": 1,
                "cwds": [],
                "open_paths": [],
                "cargo_targets": [],
            });
            if !matches!(
                case,
                "error" | "empty" | "empty-explicit" | "writer-empty-complete"
            ) {
                reply["cwds"] = serde_json::json!([temp.path().as_os_str().as_encoded_bytes()]);
                reply["unreadable_processes"] = serde_json::json!({ "17": "fixture" });
            }
            if !matches!(case, "empty" | "partial") {
                reply["own_processes_complete"] =
                    serde_json::json!(matches!(case, "writer-complete" | "writer-empty-complete"));
                reply["blocking_processes"] = if case == "writer-partial" {
                    serde_json::json!(["17"])
                } else {
                    serde_json::json!([])
                };
            }
            let script = if case == "error" {
                "#!/bin/sh\nexit 1\n".to_owned()
            } else {
                format!("#!/bin/sh\nprintf '%s' '{reply}'\n")
            };
            crate::executable_test_support::write_executable(&reader, &script);
            let output = Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "automatic_reap::tests::authority_cases::hand_writer_gate_refuses_empty_inventory_and_accepts_partial_replies",
                    "--nocapture",
                ])
                .env(CHILD, case)
                .env("PG_PROCESS_INVENTORY", "reader")
                .env("PG_PROCESS_CWD_READER", &reader)
                .env("PLANGRAPH_SPAWN_STATE", temp.path())
                .env("PG_PINS", temp.path().join("pins.json"))
                .env("HOME", temp.path())
                .env("XDG_CONFIG_HOME", temp.path())
                .env_remove("PLANGRAPH_HAND_WRITER_ROOTS")
                .output().unwrap();
            assert_child(output);
        }
        return;
    }
    fs::write(env::var_os("PG_PINS").unwrap(), "[]").unwrap();
    let fixture = Fixture::new();
    let clone = fixture.clone("one");
    let target = cache(&clone);
    let case = env::var(CHILD).unwrap();
    let site = PathBuf::from(env::var_os("HOME").unwrap()).join(".config/plangraph");
    fs::create_dir_all(&site).unwrap();
    let settings = site.join("hand-writer-reaper.env");
    match case.as_str() {
        "writer-partial" | "writer-complete" | "writer-empty-complete" => {
            fs::write(
                &settings,
                format!(
                    "PLANGRAPH_HAND_WRITER_ROOTS={}\n",
                    fixture.roots[0].display()
                ),
            )
            .unwrap();
        }
        "malformed" => fs::write(&settings, "malformed\n").unwrap(),
        "unreadable" => fs::create_dir(&settings).unwrap(),
        _ => {}
    }
    let result = hand_writer_roots().and_then(|roots| {
        with_cleanup(Duration::from_secs(30), &roots, |cleanup, report| {
            fixture.inspect(cleanup, Mode::TargetsOnly, &|_, _, _| Ok(closed()), report);
        })
    });
    if matches!(case.as_str(), "malformed" | "unreadable") {
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("hand-writer settings unavailable"));
        assert!(target.is_dir());
        fs::remove_dir_all(site).unwrap();
        return;
    }
    if settings.exists() {
        fs::remove_file(settings).unwrap();
    }
    let report = result.unwrap();
    let reason = match case.as_str() {
        "error" => "process inventory unavailable",
        "empty" | "empty-explicit" => {
            "process inventory unavailable: empty process inventory (no working directories)"
        }
        "writer-partial" => {
            "process inventory unavailable: process_inventory_unreadable: PID 17 (fixture)"
        }
        "writer-empty-complete" => "process inventory unavailable: process_inventory_unreadable",
        "partial" | "partial-incomplete" | "writer-complete" => {
            assert!(!target.exists(), "{report:?}");
            assert!(clone.is_dir(), "{report:?}");
            assert!(report.freed_bytes > 0, "{report:?}");
            return;
        }
        case => panic!("unknown process inventory fixture: {case}"),
    };
    assert!(target.is_dir(), "{report:?}");
    kept(&report, &target, reason);
}
