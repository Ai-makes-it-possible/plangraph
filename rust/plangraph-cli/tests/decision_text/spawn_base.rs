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
        (row.replace('\n', "\r\n"), None),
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
    use pyo3::{prelude::*, types::PyDict};
    use sha2::{Digest, Sha256};
    const WORKER: &str = "PG_TEST_WAIVER_WORKER";
    if let Some(worker) = std::env::var_os(WORKER) {
        let authorized = std::env::var_os("PG_TEST_WAIVER_OPERATOR").is_some();
        let controller = std::env::var("PG_TEST_WAIVER_CONTROLLER").ok();
        Python::attach(|py| -> PyResult<()> {
            let base_fresh = py.import("plangraph.spawner.base_fresh")?;
            let asyncio = py.import("asyncio")?;
            let worker = worker.into_string().unwrap();
            let mock = py.import("unittest.mock")?.getattr("Mock")?;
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
                    let base = std::env::var("PG_TEST_WAIVER_BASE").unwrap();
                    let cached = std::env::var("PG_TEST_WAIVER_CACHED").unwrap();
                    diff.set_item("repo", &worker)?;
                    diff.set_item("base", base)?;
                    diff.set_item("head", &cached)?;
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
                let result = asyncio.call_method1("run", (admit,))?.extract::<bool>()?;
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
                }
            }
            Ok(())
        })
        .unwrap();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (worker, worker_origin) = data_repo(dir.path(), "more recent worker origin\n");
    let head = |repo: &Path, reference: &str| {
        let output = Command::new("git")
            .current_dir(repo)
            .args(["rev-parse", reference])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let base = head(&worker, "HEAD");
    let origin = head(&worker_origin, "refs/heads/main");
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
        "cached-origin",
        "controller-moved",
    ] {
        let scenario = dir.path().join(case);
        fs::create_dir(&scenario).unwrap();
        let source = if case == "judge" { "judge" } else { "operator" };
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
        for name in ["SystemRoot", "WINDIR", "PATHEXT"] {
            if let Some(value) = std::env::var_os(name) {
                child.env(name, value);
            }
        }
        if matches!(case, "cached-origin" | "controller-moved") {
            let fetched = pg_worker_core::git_test_support::command(&worker)
                .args([
                    "fetch",
                    "origin",
                    "refs/heads/main:refs/remotes/origin/main",
                ])
                .output()
                .unwrap();
            assert!(fetched.status.success(), "{fetched:?}");
            let controller = if case == "controller-moved" {
                let author = dir.path().join("data");
                for args in [
                    &["commit", "--allow-empty", "-m", "controller advances"][..],
                    &["push", "origin", "HEAD:main"],
                ] {
                    let changed = pg_worker_core::git_test_support::command(&author)
                        .args(args)
                        .output()
                        .unwrap();
                    assert!(changed.status.success(), "{changed:?}");
                }
                // The worker still has the prior cached tip and the matching waiver.
                head(&worker_origin, "refs/heads/main")
            } else {
                origin.clone()
            };
            let bundle = scenario.join("review.bundle");
            for args in [
                &["update-ref", "refs/review/base", &base][..],
                &["update-ref", "refs/review/head", &origin],
                &[
                    "bundle",
                    "create",
                    bundle.to_str().unwrap(),
                    "refs/review/base",
                    "refs/review/head",
                ],
            ] {
                let staged = pg_worker_core::git_test_support::command(&worker)
                    .args(args)
                    .output()
                    .unwrap();
                assert!(staged.status.success(), "{staged:?}");
            }
            let prompt = b"Review the synthetic decision-reader fixture.";
            fs::write(scenario.join("prompt.txt"), prompt).unwrap();
            let proof = json!({
                "repo": worker, "base": base, "head": origin, "origin": controller,
                "directory": scenario,
                "sha256": format!("{:x}", Sha256::digest(fs::read(&bundle).unwrap())),
                "prompt_sha256": format!("{:x}", Sha256::digest(prompt)),
            });
            child
                .env("PG_TEST_WAIVER_BASE", &base)
                .env("PG_TEST_WAIVER_CACHED", &origin)
                .env("PG_TEST_WAIVER_CONTROLLER", controller)
                .env("PLANGRAPH_PLACED_HOST", "fixture")
                .env("PLANGRAPH_REVIEW_BUNDLE_INPUT", proof.to_string());
        }
        if matches!(case, "operator" | "cached-origin") {
            child.env("PG_TEST_WAIVER_OPERATOR", "1");
        }
        let output = child.output().unwrap();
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
