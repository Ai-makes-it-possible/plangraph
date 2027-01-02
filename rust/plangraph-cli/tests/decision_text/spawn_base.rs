use super::*;

const WAIVER_LOG: &str = "policy/waivers.md";
const BASE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ORIGIN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const WAIVER_ARGS: &[&str] = &["check-spawn-base", "D-42", BASE, ORIGIN];

/// Both authority CLI verbs need a well-typed declaration of a complete Keeper view.
#[test]
fn decision_authority_cli_refuses_malformed_keeper_visibility() {
    let dir = tempfile::tempdir().unwrap();
    let row = &waiver_cases()[0].0;
    for bad in [
        None,
        Some(json!("false")),
        Some(json!(null)),
        Some(json!(0)),
    ] {
        let mut reply = document(row, false);
        match bad {
            Some(value) => reply["partial"] = value,
            None => {
                reply.as_object_mut().unwrap().remove("partial");
            }
        }
        for args in [WAIVER_ARGS, &["text", "D-42"][..], &["export"][..]] {
            refused(
                keeper_reply(dir.path(), reply.clone(), args),
                "missing visibility information",
            );
        }
    }
}

/// Exercise the same authority and scope failures on both decision sources.
fn waiver_cases() -> Vec<(String, Option<&'static str>)> {
    let row = format!(
        "| D-42 | demo | Source: operator Waives: spawn-base:{BASE} Origin: {ORIGIN} | router | |\n"
    );
    vec![
        (row.clone(), None),
        (
            row.replace(
                "Source: operator",
                "Corrected the base recorded in the handoff. Source: operator",
            ),
            None,
        ),
        (row.replace('\n', "\r\n"), None),
        (
            row.replace("D-42", &format!("D-{}42", "0".repeat(4298))),
            None,
        ),
        (
            row.replace("D-42", &format!("D-{}42", "0".repeat(4299))),
            Some("unreadable"),
        ),
        (
            format!("{row}~~~\r\n```\u{2028}| D-43 | demo | Withdraws D-42 |\r\n~~~\r\n"),
            Some("withdrawn"),
        ),
        (
            format!("{row}~~~\r\n```\u{2028}| D-43 | demo | Withdraws D-41 |\r\n~~~\r\n"),
            None,
        ),
        (
            format!("{row}~~~\n```\u{2028}| D-43 | demo | Withdraws D-٠４٢ |\n~~~\n"),
            Some("withdrawn"),
        ),
        (String::new(), Some("empty")),
        (
            format!("| D-43 | demo | Withdraws D-42 |\n{row}"),
            Some("withdrawn"),
        ),
        (
            format!("~~~\n```\n~~~\n| D-43 | demo | Withdraws D-042 |\n{row}"),
            Some("withdrawn"),
        ),
        (
            format!("{row}{}", row.replace("D-42", "D-042")),
            Some("ambiguous"),
        ),
        (
            format!("{}\u{2028}{}", row.trim_end(), row.replace("D-42", "D-042")),
            Some("ambiguous"),
        ),
        (
            row.replace("Source: operator", "**Withdrawn** Source: operator"),
            Some("withdrawn"),
        ),
        (
            format!("~~~\n```\n{row}"),
            Some("unclosed code fence in decision log at line 1"),
        ),
        (
            format!("{row}~~~~\n~~~\n| D-43 | demo | Withdraws D-42 |\n"),
            Some("unclosed code fence in decision log at line 2"),
        ),
        (row.replace("D-42", "D-43"), Some("missing")),
        (row.replace("D-42", "D-42b"), Some("missing")),
        (format!("```text\n{row}```\n"), Some("missing")),
        (
            row.replace("Source: operator", "Source: judge"),
            Some("operator"),
        ),
        (
            row.replace("Source: operator", "Non-Source: operator"),
            Some("operator"),
        ),
        (row.replace("spawn-base:", "other-scope:"), Some("base")),
        (row.replace(BASE, &format!("{BASE}0")), Some("base")),
        (row.replace(ORIGIN, BASE), Some("origin")),
        (row.replace(ORIGIN, &format!("{ORIGIN}0")), Some("origin")),
        (
            row.replace("Source: operator", "plain text | Source: operator"),
            Some("operator"),
        ),
    ]
}

/// A caller's global Git URL rules cannot redirect the authoritative read.
#[test]
fn spawn_base_waiver_ignores_global_origin_rewrites() {
    let root = tempfile::tempdir().unwrap();
    let (row, _) = &waiver_cases()[0];
    let withdrawn = format!("| D-43 | demo | Withdraws D-42 |\n{row}");
    let (repo, _) = data_repo_with_log(root.path(), WAIVER_LOG, &withdrawn);
    let other = root.path().join("other");
    fs::create_dir(&other).unwrap();
    let (_, impostor) = data_repo_with_log(&other, WAIVER_LOG, row);
    let origin = Command::new("git")
        .current_dir(&repo)
        .args(["config", "--local", "--get", "remote.origin.url"])
        .output()
        .unwrap();
    assert!(origin.status.success(), "{origin:?}");
    let origin = String::from_utf8(origin.stdout).unwrap();
    fs::write(
        root.path().join(".gitconfig"),
        format!(
            "[url \"{}\"]\n\tinsteadOf = {}\n",
            impostor.display(),
            origin.trim()
        ),
    )
    .unwrap();
    let path = repo.join(WAIVER_LOG);
    refused(
        decision_cli(
            root.path(),
            &[("PLANGRAPH_BASE_DECISIONS_FILE", path.to_str().unwrap())],
            WAIVER_ARGS,
        ),
        "withdrawn",
    );
    let explicit = root.path().join("explicit-git-config");
    fs::rename(root.path().join(".gitconfig"), &explicit).unwrap();
    refused(
        decision_cli(
            root.path(),
            &[
                ("PLANGRAPH_BASE_DECISIONS_FILE", path.to_str().unwrap()),
                ("GIT_CONFIG_GLOBAL", explicit.to_str().unwrap()),
            ],
            WAIVER_ARGS,
        ),
        "withdrawn",
    );
}

/// A waiver prints no row text on either success or failure.
fn waiver_result(output: Output, reason: Option<&str>) {
    if let Some(reason) = reason {
        refused(output, reason);
    } else {
        assert!(output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
    }
}

/// Fetch the configured log path, ignoring both stale tracking state and local edits.
#[test]
fn spawn_base_waiver_reads_protected_log() {
    let cases = waiver_cases();
    let (local_operator, _) = &cases[0];
    for (text, reason) in &cases {
        let root = tempfile::tempdir().unwrap();
        let (repo, _) = data_repo_with_log(root.path(), WAIVER_LOG, text);
        let path = repo.join(WAIVER_LOG);
        if reason.is_some() {
            fs::write(&path, local_operator).unwrap();
        }
        waiver_result(
            decision_cli(
                root.path(),
                &[("PLANGRAPH_BASE_DECISIONS_FILE", path.to_str().unwrap())],
                WAIVER_ARGS,
            ),
            *reason,
        );
    }
}

/// A strict fence cannot hide a duplicate recognized by the old log authority.
#[test]
fn spawn_base_waiver_refuses_legacy_mixed_fence_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let row = &waiver_cases()[0].0;
    let text =
        format!("{row}~~~\u{2028}```\u{2028}| D-042 | demo | quoted duplicate |\u{2028}~~~\n");
    let (repo, _) = data_repo_with_log(dir.path(), WAIVER_LOG, &text);
    let path = repo.join(WAIVER_LOG);
    refused(
        decision_cli(
            dir.path(),
            &[("PLANGRAPH_BASE_DECISIONS_FILE", path.to_str().unwrap())],
            WAIVER_ARGS,
        ),
        "ambiguous",
    );
    let hidden = format!("~~~\n```\n| D-43 | demo | Example only |\n~~~\n{row}");
    let other = tempfile::tempdir().unwrap();
    let (repo, _) = data_repo_with_log(other.path(), WAIVER_LOG, &hidden);
    let path = repo.join(WAIVER_LOG);
    refused(
        decision_cli(
            other.path(),
            &[("PLANGRAPH_BASE_DECISIONS_FILE", path.to_str().unwrap())],
            WAIVER_ARGS,
        ),
        "missing",
    );
    let withdrawn = format!("{row}~~~\n```\n| D-43 | demo | Withdraws D-42 |\n~~~\n");
    let declined = tempfile::tempdir().unwrap();
    let (repo, _) = data_repo_with_log(declined.path(), WAIVER_LOG, &withdrawn);
    let path = repo.join(WAIVER_LOG);
    refused(
        decision_cli(
            declined.path(),
            &[("PLANGRAPH_BASE_DECISIONS_FILE", path.to_str().unwrap())],
            WAIVER_ARGS,
        ),
        "withdrawn",
    );
}

/// Read current Keeper rows without consulting a configured log path.
#[test]
fn spawn_base_waiver_reads_keeper() {
    let root = tempfile::tempdir().unwrap();
    for (text, reason) in waiver_cases() {
        waiver_result(
            keeper_reply(root.path(), document(&text, false), WAIVER_ARGS),
            reason,
        );
    }
    let (row, _) = &waiver_cases()[0];
    let quoted = format!("~~~\n| D-43 | demo | Withdraws D-42 |\n~~~\n{row}");
    waiver_result(
        keeper_reply(root.path(), document(&quoted, false), WAIVER_ARGS),
        None,
    );
    for (mixed, reason) in [
        (
            format!("~~~\n```\n| D-43 | demo | Example only |\n~~~\n{row}"),
            "missing",
        ),
        (
            format!("{row}\n~~~\n```\u{2028}| D-042 | demo | Duplicate |\n~~~\n"),
            "ambiguous",
        ),
        (
            format!("{row}\r\n~~~\r\n```\u{2028}| D-43 | demo | Withdraws D-42 |\r\n~~~\r\n"),
            "withdrawn",
        ),
    ] {
        refused(
            keeper_reply(root.path(), document(&mixed, false), WAIVER_ARGS),
            reason,
        );
    }
    refused(
        keeper_reply(root.path(), document(row, true), WAIVER_ARGS),
        "partial",
    );
}

/// An unreadable or incomplete authority cannot grant a spawn-base exception.
#[test]
fn spawn_base_waiver_refuses_unreadable_sources() {
    let root = tempfile::tempdir().unwrap();
    let (row, _) = &waiver_cases()[0];
    let (repo, origin) = data_repo_with_log(root.path(), WAIVER_LOG, row);
    let path = repo.join(WAIVER_LOG);
    fs::write(&path, row).unwrap();
    let settings = [("PLANGRAPH_BASE_DECISIONS_FILE", path.to_str().unwrap())];
    refused(
        decision_cli(root.path(), &[], WAIVER_ARGS),
        "PLANGRAPH_BASE_DECISIONS_FILE",
    );
    fs::rename(origin, root.path().join("offline.git")).unwrap();
    refused(
        decision_cli(root.path(), &settings, WAIVER_ARGS),
        "data origin",
    );
    refused(
        keeper_decision_cli(root.path(), "http://127.0.0.1:0", WAIVER_ARGS),
        "Keeper decision source",
    );
}

/// Run both Python admission boundaries with the real CLI and separate protected repositories.
#[test]
fn spawner_admission_honors_only_the_unique_protected_operator_waiver() {
    use pyo3::{exceptions::PyStopIteration, prelude::*, types::PyDict};
    const WORKER: &str = "PG_TEST_WAIVER_WORKER";
    if let Some(worker) = std::env::var_os(WORKER) {
        let authorized = std::env::var_os("PG_TEST_WAIVER_OPERATOR").is_some();
        let controller = std::env::var("PG_TEST_WAIVER_CONTROLLER").ok();
        Python::attach(|py| -> PyResult<()> {
            let base_fresh = py.import("plangraph.spawner.base_fresh")?;
            let asyncio = py.import("asyncio")?;
            let worker = worker.into_string().unwrap();
            let mocks = py.import("unittest.mock")?;
            let mock = mocks.getattr("Mock")?;
            let inline = std::env::var_os("PG_TEST_INLINE_ADMISSION").is_some();
            if inline {
                // Keep all admission functions real while avoiding a scheduler socket in restricted fixtures.
                let options = PyDict::new(py);
                options.set_item("side_effect", py.import("operator")?.getattr("call")?)?;
                let to_thread = mocks.getattr("AsyncMock")?.call((), Some(&options))?;
                asyncio.setattr("to_thread", to_thread)?;
            }
            let options = PyDict::new(py);
            options.set_item("wraps", base_fresh.getattr("_decision_waives")?)?;
            let lookup = mock.call((), Some(&options))?;
            base_fresh.setattr("_decision_waives", &lookup)?;
            for (index, launch) in [false, true].into_iter().enumerate() {
                let save = mock.call0()?;
                let args = PyDict::new(py);
                args.set_item("_save", &save)?;
                let service = py
                    .import("types")?
                    .getattr("SimpleNamespace")?
                    .call((), Some(&args))?;
                let record = PyDict::new(py);
                record.set_item("role", "implement")?;
                record.set_item("cwd", &worker)?;
                let card = PyDict::new(py);
                card.set_item("base_decision", "D-42")?;
                if controller.is_some() {
                    record.set_item("role", "review")?;
                    let diff = PyDict::new(py);
                    let cached = std::env::var("PG_TEST_WAIVER_CACHED").unwrap();
                    let head = std::env::var("PG_TEST_WAIVER_REVIEW_HEAD").unwrap();
                    diff.set_item("repo", &worker)?;
                    diff.set_item("base", &cached)?;
                    diff.set_item("head", head)?;
                    card.set_item("diff_ref", &diff)?;
                    let conflict = PyDict::new(py);
                    conflict.set_item("return_value", false)?;
                    base_fresh.setattr("merges_cleanly", mock.call((), Some(&conflict))?)?;
                }
                let options = PyDict::new(py);
                options.set_item("launch", launch)?;
                let admit = base_fresh
                    .getattr("admit_base")?
                    .call((&service, &record, &card), Some(&options))?;
                let result = if inline {
                    let finished = admit.call_method1("send", (py.None(),)).unwrap_err();
                    assert!(finished.is_instance_of::<PyStopIteration>(py), "{finished}");
                    finished.value(py).getattr("value")?.extract::<bool>()?
                } else {
                    asyncio.call_method1("run", (admit,))?.extract::<bool>()?
                };
                assert_eq!(result, authorized, "launch={launch}");
                if let Some(origin) = &controller {
                    let proof = record.get_item("review_input")?.unwrap();
                    assert_eq!(proof.get_item("origin")?.extract::<String>()?, *origin);
                }
                let controller_moved = controller.is_some() && !authorized;
                assert_eq!(
                    lookup.getattr("call_count")?.extract::<usize>()?,
                    if controller_moved { 0 } else { index + 1 },
                    "authority lookups through launch={launch}"
                );
                assert_eq!(
                    save.getattr("call_count")?.extract::<usize>()?,
                    usize::from(launch || !authorized)
                );
                if authorized {
                    assert_eq!(
                        record
                            .get_item("base_decision")?
                            .unwrap()
                            .extract::<String>()?,
                        "D-42"
                    );
                    assert_eq!(record.contains("base_admitted")?, launch);
                    if controller.is_some() {
                        let call = lookup.getattr("call_args")?.getattr("args")?;
                        assert_eq!(call.get_item(1)?.get_item("behind")?.extract::<usize>()?, 2);
                        assert_eq!(
                            record.get_item("base_sha")?.unwrap().extract::<String>()?,
                            std::env::var("PG_TEST_WAIVER_CACHED").unwrap()
                        );
                    }
                } else {
                    assert_eq!(
                        record.get_item("reason")?.unwrap().extract::<String>()?,
                        if controller_moved {
                            "base_stale: cached origin differs from the controller tip"
                        } else {
                            "base_stale: behind=1"
                        }
                    );
                    assert_eq!(record.get_item("exit_code")?.unwrap().extract::<i32>()?, 1);
                    if controller_moved {
                        assert_eq!(record.get_item("behind")?.unwrap().extract::<usize>()?, 2);
                        assert!(!record.contains("base_admitted")?);
                    }
                }
            }
            Ok(())
        })
        .unwrap();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (worker, worker_origin) = data_repo(dir.path(), "more recent worker origin\n");
    let base = fixture_git(&worker, &["rev-parse", "HEAD"]);
    let bin = Path::new(env!("CARGO_BIN_EXE_plangraph")).parent().unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin.to_owned())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    for case in [
        "operator",
        "judge",
        "offline",
        "duplicate",
        "legacy-duplicate",
        "unicode-withdrawn",
        "keeper-operator",
        "keeper-unicode-withdrawn",
        "cached-origin",
        "controller-moved",
    ] {
        let scenario = dir.path().join(case);
        fs::create_dir(&scenario).unwrap();
        let source = if case == "judge" { "judge" } else { "operator" };
        if case == "cached-origin" {
            advance_fixture_origin(&dir.path().join("data"), "second upstream commit");
        }
        let origin = fixture_git(&worker_origin, &["rev-parse", "refs/heads/main"]);
        let local = format!(
            "| D-42 | demo | Source: operator Waives: spawn-base:{base} Origin: {origin} |"
        );
        let mut row = local.replace("Source: operator", &format!("Source: {source}"));
        if case == "duplicate" {
            row.push_str("\u{2028}| D-042 | demo | duplicate |");
        }
        if case == "legacy-duplicate" {
            row.push_str("\n~~~\n```\u{2028}| D-042 | demo | historical duplicate |\n~~~\n");
        }
        if case.ends_with("unicode-withdrawn") {
            row.push_str("\n~~~\n```\u{2028}| D-43 | demo | Withdraws D-٠４٢ |\n~~~\n");
        }
        let (authority, remote) = data_repo_with_log(&scenario, WAIVER_LOG, &row);
        let authority_log = authority.join(WAIVER_LOG);
        fs::write(&authority_log, local).unwrap();
        if case == "offline" {
            fs::rename(remote, scenario.join("offline.git")).unwrap();
        }
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .env_clear()
            .env("PATH", &path)
            .env("HOME", &scenario)
            .env("USERPROFILE", &scenario)
            .env("TEMP", &scenario)
            .env("TMP", &scenario)
            .env(
                "PYTHONPATH",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src"),
            )
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", scenario.join("no-gitconfig"))
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env("PLANGRAPH_BASE_DECISIONS_FILE", authority_log)
            .env(WORKER, &worker)
            .args([
                "--exact",
                "spawn_base::spawner_admission_honors_only_the_unique_protected_operator_waiver",
            ]);
        for name in [
            "SystemRoot",
            "WINDIR",
            "PATHEXT",
            "LD_LIBRARY_PATH",
            "DYLD_LIBRARY_PATH",
            "DYLD_FALLBACK_LIBRARY_PATH",
            "LIBPATH",
            "SHLIB_PATH",
            "PG_TEST_INLINE_ADMISSION",
        ] {
            if let Some(value) = std::env::var_os(name) {
                child.env(name, value);
            }
        }
        if matches!(case, "cached-origin" | "controller-moved") {
            fixture_git(&worker, &["checkout", "--detach", &base]);
            fixture_git(
                &worker,
                &[
                    "fetch",
                    "origin",
                    "refs/heads/main:refs/remotes/origin/main",
                ],
            );
            assert_eq!(
                fixture_git(
                    &worker,
                    &["rev-list", "--count", &format!("{base}..{origin}")]
                ),
                "2"
            );
            let controller = if case == "controller-moved" {
                advance_fixture_origin(&dir.path().join("data"), "controller advances");
                // The worker still has the prior cached tip and the matching waiver.
                fixture_git(&worker_origin, &["rev-parse", "refs/heads/main"])
            } else {
                origin.clone()
            };
            let (head, proof) = review_bundle(&worker, &scenario, &origin, &controller);
            child
                .env("PG_TEST_WAIVER_CACHED", &origin)
                .env("PG_TEST_WAIVER_REVIEW_HEAD", head)
                .env("PG_TEST_WAIVER_CONTROLLER", controller)
                .env("PLANGRAPH_PLACED_HOST", "fixture")
                .env("PLANGRAPH_REVIEW_BUNDLE_INPUT", proof.to_string());
        }
        if matches!(case, "operator" | "keeper-operator" | "cached-origin") {
            child.env("PG_TEST_WAIVER_OPERATOR", "1");
        }
        let output = if case.starts_with("keeper-") {
            let config = scenario.join("site.toml");
            let token = scenario.join("token");
            fs::write(&config, "[keeper]\ndecision_source = \"keeper\"\n").unwrap();
            fs::write(&token, "fixture-token").unwrap();
            with_keeper_document(document(&row, false), 2, |url| {
                child
                    .env("PLANGRAPH_SITE_CONFIG", config)
                    .env("PG_TOKEN_FILE", token)
                    .env("PG_URL", url)
                    .output()
                    .unwrap()
            })
        } else {
            child.output().unwrap()
        };
        assert!(output.status.success(), "{case}: {output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(
            stdout.lines().any(|line| line == "running 1 test"),
            "{case}: {stdout}"
        );
        assert!(
            stdout.contains("test result: ok. 1 passed;"),
            "{case}: {stdout}"
        );
    }
}

/// Advance the controller without updating the detached worker's cached origin.
fn advance_fixture_origin(author: &Path, message: &str) {
    for args in [
        &["commit", "--allow-empty", "-m", message][..],
        &["push", "origin", "HEAD:main"],
    ] {
        fixture_git(author, args);
    }
}

/// Run local Git only in an isolated fixture repository.
fn fixture_git(repo: &Path, args: &[&str]) -> String {
    let result = pg_worker_core::git_test_support::command(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{args:?}: {result:?}");
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

/// Stage and verify a review of the cached tip without advancing the worker checkout.
fn review_bundle(
    worker: &Path,
    directory: &Path,
    cached: &str,
    controller: &str,
) -> (String, Value) {
    use sha2::{Digest, Sha256};
    let head = fixture_git(
        worker,
        &[
            "commit-tree",
            &format!("{cached}^{{tree}}"),
            "-p",
            cached,
            "-m",
            "reviewed head",
        ],
    );
    let bundle = directory.join("review.bundle");
    let bundle_path = bundle.to_str().unwrap();
    fixture_git(worker, &["update-ref", "refs/review/base", cached]);
    fixture_git(worker, &["update-ref", "refs/review/head", &head]);
    fixture_git(
        worker,
        &[
            "bundle",
            "create",
            bundle_path,
            "refs/review/base",
            "refs/review/head",
        ],
    );
    fixture_git(worker, &["bundle", "verify", bundle_path]);
    let prompt = b"Review the synthetic decision-reader fixture.";
    fs::write(directory.join("prompt.txt"), prompt).unwrap();
    let proof = json!({
        "repo": worker, "base": cached, "head": head, "origin": controller,
        "directory": directory,
        "sha256": format!("{:x}", Sha256::digest(fs::read(&bundle).unwrap())),
        "prompt_sha256": format!("{:x}", Sha256::digest(prompt)),
    });
    (head, proof)
}

/// Validate both controller cases and their real protected waiver without a Python event loop.
#[test]
fn bundle_waiver_fixture_has_exact_cached_ancestry_and_protected_authority() {
    let dir = tempfile::tempdir().unwrap();
    let (worker, remote) = data_repo(dir.path(), "first upstream change\n");
    let base = fixture_git(&worker, &["rev-parse", "HEAD"]);
    fixture_git(&worker, &["checkout", "--detach", &base]);
    let upstream = dir.path().join("data");
    advance_fixture_origin(&upstream, "second upstream change");
    fixture_git(
        &worker,
        &[
            "fetch",
            "origin",
            "refs/heads/main:refs/remotes/origin/main",
        ],
    );
    let cached = fixture_git(&worker, &["rev-parse", "refs/remotes/origin/main"]);
    for advanced in [false, true] {
        let scenario = dir
            .path()
            .join(if advanced { "advanced" } else { "unchanged" });
        fs::create_dir(&scenario).unwrap();
        if advanced {
            advance_fixture_origin(&upstream, "controller moved independently");
        }
        let controller = fixture_git(&remote, &["rev-parse", "refs/heads/main"]);
        assert_eq!(controller != cached, advanced);
        let (review, proof) = review_bundle(&worker, &scenario, &cached, &controller);
        assert_eq!(fixture_git(&worker, &["rev-parse", "HEAD"]), base);
        assert_eq!(
            fixture_git(&worker, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "HEAD"
        );
        assert_eq!(
            fixture_git(
                &worker,
                &["rev-list", "--count", &format!("{base}..{cached}")]
            ),
            "2"
        );
        assert_eq!(
            fixture_git(&worker, &["rev-parse", &format!("{review}^")]),
            cached
        );
        assert_eq!(proof["origin"], controller);
        let row = format!(
            "| D-42 | demo | Source: operator Waives: spawn-base:{base} Origin: {cached} |"
        );
        let (authority, _) = data_repo_with_log(&scenario, WAIVER_LOG, &row);
        let log = authority.join(WAIVER_LOG);
        let settings = [("PLANGRAPH_BASE_DECISIONS_FILE", log.to_str().unwrap())];
        waiver_result(
            decision_cli(
                &scenario,
                &settings,
                &["check-spawn-base", "D-42", &base, &cached],
            ),
            None,
        );
    }
}
