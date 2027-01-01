use super::*;

const HEADER: &str = "| Id | Project | Decision | By | Why |\n|---|---|---|---|---|\n";
const ORDER: &str = "| D-42 | demo | Review this fixture. Waives: oversight-live | operator | |\n";

/// The public seat recorder and grant command both follow configured authority.
#[test]
fn operator_decision_authorizes_only_a_unique_active_row_on_both_sources() {
    for (rows, reason) in [
        (ORDER.to_owned(), None),
        (
            format!("{ORDER}| D-43 | demo | Withdraws D-٠４٢ | router | |\n"),
            Some("withdrawn"),
        ),
        (format!("{ORDER}{ORDER}"), Some("ambiguous")),
        (ORDER.replace("D-42", "D-43"), Some("missing")),
        (format!("{ORDER}~~~\n"), Some("unclosed code fence")),
        (
            ORDER.replace("| operator |", "| judge |"),
            Some("operator author"),
        ),
        (
            format!("{ORDER}~~~\n```\n{}~~~\n", ORDER.replace("D-42", "D-042")),
            Some("ambiguous"),
        ),
    ] {
        let text = format!("{HEADER}{rows}");
        let root = tempfile::tempdir().unwrap();
        let (repo, _) = data_repo(root.path(), &text);
        for cli_args in [
            &["check-review-seat", "D-42 operator fixture"][..],
            &["check-oversight-grant", "D-42", "oversight-live"][..],
        ] {
            let log = decision_cli(
                root.path(),
                &[("PG_DATA_DIR", repo.to_str().unwrap())],
                cli_args,
            );
            let keeper = keeper_reply(root.path(), document(&text, false), cli_args);
            for output in [log, keeper] {
                if let Some(reason) = reason {
                    refused(output, reason);
                } else {
                    assert!(output.status.success(), "{output:?}");
                }
            }
        }
    }
}

/// Never accept a scope in an example, a different cell or a longer token.
#[test]
fn oversight_decision_requires_the_exact_scope_in_the_decision_cell() {
    for text in [
        ORDER.replace("Waives: oversight-live", "Waives: oversight-live-extra"),
        ORDER.replace("Waives: oversight-live", "Example `Waives: oversight-live`"),
        ORDER.replace(
            "Waives: oversight-live | operator |",
            "| operator | Waives: oversight-live",
        ),
        ORDER.replace("Waives: oversight-live", "Non-Waives: oversight-live"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let reply = document(&format!("{HEADER}{text}"), false);
        refused(
            keeper_reply(
                root.path(),
                reply,
                &["check-oversight-grant", "D-42", "oversight-live"],
            ),
            "exact oversight-live scope",
        );
    }
}

#[test]
fn seat_record_uses_protected_and_keeper_authority_instead_of_the_index() {
    let root = tempfile::tempdir().unwrap();
    let (repo, _) = data_repo(root.path(), &format!("{HEADER}{ORDER}"));
    fs::write(repo.join("router/decisions-index.tsv"), "D-42\toperator\n").unwrap();
    let head = "a".repeat(40);
    let seat = root.path().join("run-record");
    fs::create_dir(&seat).unwrap();
    fs::write(
        seat.join("record.json"),
        json!({"run_id":"run-record","status":"completed","exit_code":0,
            "role":"review","item_key":"demo:TEST","completion":{"head_sha":head},
            "attempts":[{}],"served_model":"gpt-6.2-sol",
            "finish_reason":"stop","override_reason":"D-42 operator fixture",
            "stdout_tail":"VERDICT: REQUEST_CHANGES"})
        .to_string(),
    )
    .unwrap();
    let run = |repo: &Path, keeper: Option<&str>, router_profile: bool| {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let bin = Path::new(env!("CARGO_BIN_EXE_plangraph")).parent().unwrap();
        let path = std::env::join_paths(
            std::iter::once(bin.to_owned())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let mut command = Command::new(if cfg!(windows) {
            "python.exe"
        } else {
            "python3"
        });
        command
            .env_clear()
            .env("PATH", path)
            .env("HOME", root.path())
            .env("USERPROFILE", root.path())
            .env("PYTHONPATH", manifest.join("../../src"))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PG_DATA_DIR", repo)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ALLOW_PROTOCOL", "file")
            .arg(manifest.join("../../tools/seat_verdict.py"))
            .args([
                "--dry-run",
                "--head",
                &head,
                "--key",
                "demo:TEST",
                "--writer-family",
                "anthropic",
                "--seat-dir",
            ])
            .arg(&seat)
            .arg("--token-dir")
            .arg(root.path());
        for name in ["SystemRoot", "WINDIR", "PATHEXT"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        if let Some(url) = keeper {
            let token = root.path().join("fixture-authorization");
            let site = root.path().join("fixture-site.toml");
            fs::write(&token, "fixture-token").unwrap();
            if router_profile {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
                }
                fs::write(&site, format!(
                    "[keeper]\ndecision_source = \"keeper\"\nurl = {url:?}\n[keeper.profiles.router]\ntoken_file = \"~/fixture-authorization\"\n"
                )).unwrap();
            } else {
                fs::write(&site, "[keeper]\ndecision_source = \"keeper\"\n").unwrap();
                command.env("PG_TOKEN_FILE", token);
            }
            command
                .env("PG_URL", url)
                .env("PLANGRAPH_SITE_CONFIG", site);
        }
        command.output().unwrap()
    };
    let output = run(&repo, None, false);
    assert!(output.status.success(), "{output:?}");
    // Keeper's withdrawal wins even though protected Git and the stale index grant the order.
    let withdrawn = format!("{HEADER}{ORDER}| D-43 | demo | Withdraws D-42 | router | |\n");
    let output = with_keeper_document(document(&withdrawn, false), 1, |url| {
        run(&repo, Some(url), false)
    });
    refused(output, "pinned seat");
    for (case, text, _reason) in [
        ("withdrawn", withdrawn, "withdrawn"),
        ("duplicate", format!("{HEADER}{ORDER}{ORDER}"), "ambiguous"),
        (
            "missing",
            format!("{HEADER}{}", ORDER.replace("D-42", "D-43")),
            "missing",
        ),
        (
            "broken",
            format!("{HEADER}{ORDER}~~~\n"),
            "unclosed code fence",
        ),
        (
            "wrong-author",
            format!("{HEADER}{}", ORDER.replace("| operator |", "| judge |")),
            "operator author",
        ),
    ] {
        let scratch = root.path().join(case);
        fs::create_dir(&scratch).unwrap();
        let (protected, _) = data_repo(&scratch, &text);
        refused(run(&protected, None, false), "pinned seat");
        let output = with_keeper_document(document(&text, false), 1, |url| {
            run(&repo, Some(url), false)
        });
        refused(output, "pinned seat");
    }
    fs::remove_file(repo.join("router/decisions-index.tsv")).unwrap();
    let keeper_only = format!("{HEADER}{}", ORDER.replace("D-42", "D-80"));
    let record = seat.join("record.json");
    fs::write(
        &record,
        fs::read_to_string(&record).unwrap().replace("D-42", "D-80"),
    )
    .unwrap();
    let output = with_keeper_document(document(&keeper_only, false), 1, |url| {
        run(&repo, Some(url), true)
    });
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn verified_receipt_export_is_literal_and_cannot_authorize_document_reads() {
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir().unwrap();
    let damaged = format!("{HEADER}{ORDER}~~~\n");
    let mut reply = json!({"source":"keeper", "partial":false, "withheld":0,
        "import_id":2,"seq":0,"archived_document":damaged,
        "blob_sha256":format!("{:x}", Sha256::digest(damaged.as_bytes()))});
    let export = |reply| {
        with_keeper_request(
            "GET /v1/decision_document?verified_receipt=1 HTTP/1.1",
            reply,
            1,
            |url| keeper_decision_cli(root.path(), url, &["export", "--verified-receipt"]),
        )
    };
    let archived = export(reply.clone());
    assert!(archived.status.success(), "{archived:?}");
    assert_eq!(archived.stdout, damaged.as_bytes());
    refused(
        keeper_reply(root.path(), reply.clone(), &["export"]),
        "decision document",
    );
    refused(
        keeper_reply(
            root.path(),
            reply.clone(),
            &["check-review-seat", "D-42 operator order"],
        ),
        "document missing",
    );
    reply["blob_sha256"] = json!("invalid");
    refused(export(reply), "do not match");
}

#[test]
fn protected_claimed_close_checks_exact_spelling_and_frozen_ambiguity() {
    let base = "| D-9042 | demo | CLOSE demo:TEST | operator | |";
    for (row, reason) in [
        (format!("{base}\n"), None),
        (
            format!("{}\n", base.replace("D-9042", "D-09042")),
            Some("spelling"),
        ),
        (
            format!(
                "{base}\n~~~\n```\n{}\n~~~\n",
                base.replace("D-9042", "D-09042")
            ),
            Some("ambiguous"),
        ),
        (
            format!("{base}\n| D-9043 | demo | Withdraws D-9042 | operator | |\n"),
            Some("withdrawn"),
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let (repo, origin) = data_repo(root.path(), &format!("{HEADER}{row}"));
        let output = decision_cli(
            root.path(),
            &[],
            &["check-claimed-close", repo.to_str().unwrap(), "D-9042"],
        );
        if let Some(reason) = reason {
            refused(output, reason);
        } else {
            assert!(output.status.success(), "{output:?}");
            let selected: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(selected[1], base);
            let protected = Command::new("git")
                .current_dir(origin)
                .args(["rev-parse", "refs/heads/main"])
                .output()
                .unwrap();
            assert!(protected.status.success());
            assert_eq!(
                selected[0],
                String::from_utf8_lossy(&protected.stdout).trim()
            );
        }
    }
}

/// A saved first delivery rechecks its operator order before reading the reviewer token.
#[test]
fn saved_review_seat_refuses_a_new_withdrawal_on_both_sources() {
    let root = tempfile::tempdir().unwrap();
    let reason = "D-42 operator fixture";
    let head = "a".repeat(40);
    let binding = json!({"head":head,"round":3});
    let directory = root.path().join("seat");
    fs::create_dir(&directory).unwrap();
    fs::write(
        directory.join("record.json"),
        json!({
            "item_key":"demo:TEST","override_reason":reason,"served_model":"gpt-6.2-sol",
            "request":{"verdict_binding":binding}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        directory.join("verdict.payload.json"),
        json!({
            "family":"openai","payload":{"key":"demo:TEST","binding":binding,"ok":false}
        })
        .to_string(),
    )
    .unwrap();
    let destination = "http://127.0.0.1:0";
    let run = |repo: &Path, keeper: Option<&str>| {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let bin = Path::new(env!("CARGO_BIN_EXE_plangraph")).parent().unwrap();
        let path = std::env::join_paths(
            std::iter::once(bin.to_owned())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let mut command = Command::new(if cfg!(windows) {
            "python.exe"
        } else {
            "python3"
        });
        command
            .env_clear()
            .env("PATH", path)
            .env("HOME", root.path())
            .env("USERPROFILE", root.path())
            .env("PYTHONPATH", manifest.join("../../src"))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PG_DATA_DIR", repo)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ALLOW_PROTOCOL", "file")
            .arg(manifest.join("../../tools/seat_verdict.py"))
            .args([
                "--head",
                &head,
                "--key",
                "demo:TEST",
                "--writer-family",
                "anthropic",
                "--seat-dir",
            ])
            .arg(&directory)
            .arg("--token-dir")
            .arg(root.path().join("deliberately-absent"))
            .arg("--url")
            .arg(keeper.unwrap_or(destination));
        for name in ["SystemRoot", "WINDIR", "PATHEXT"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        if let Some(url) = keeper {
            let token = root.path().join("fixture-authorization");
            let site = root.path().join("fixture-site.toml");
            fs::write(&token, "fixture-token").unwrap();
            fs::write(&site, "[keeper]\ndecision_source = \"keeper\"\n").unwrap();
            command
                .env("PG_URL", url)
                .env("PG_TOKEN_FILE", token)
                .env("PLANGRAPH_SITE_CONFIG", site);
        }
        command.output().unwrap()
    };
    let active = format!("{HEADER}{ORDER}");
    let withdrawn = format!("{active}| D-43 | demo | Withdraws D-42 | router | |\n");
    let (repo, _) = data_repo(root.path(), &active);
    let separate = root.path().join("withdrawn");
    fs::create_dir(&separate).unwrap();
    let (retired_repo, _) = data_repo(&separate, &withdrawn);
    for output in [
        run(&repo, None),
        with_keeper_document(document(&active, false), 1, |url| run(&repo, Some(url))),
    ] {
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("send failed: FileNotFoundError"),
            "{output:?}"
        );
    }
    for output in [
        run(&retired_repo, None),
        with_keeper_document(document(&withdrawn, false), 1, |url| run(&repo, Some(url))),
    ] {
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        refused(output, "stored verdict differs");
    }
}

/// A router profile for a different endpoint cannot authorize the review's Keeper request.
#[test]
fn review_profile_does_not_cross_keeper_endpoints() {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("fixture-token");
    fs::write(&token, "fixture-only").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let site = root.path().join("site.toml");
    fs::write(
        &site,
        concat!(
            "[keeper]\ndecision_source = \"keeper\"\nurl = \"http://127.0.0.1:1\"\n",
            "[keeper.profiles.router]\ntoken_file = \"~/fixture-token\"\n",
        ),
    )
    .unwrap();
    refused(
        decision_cli(
            root.path(),
            &[
                ("PLANGRAPH_SITE_CONFIG", site.to_str().unwrap()),
                ("PG_URL", "http://127.0.0.1:0"),
            ],
            &["check-review-seat", "D-42 operator fixture"],
        ),
        "Keeper review authority differs",
    );
}

/// Ask one seat command for its verdict: stdout `true` means refused.
fn seat_answer(home: &Path, args: &[&str], input: Value) -> String {
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home)
        .arg("decision")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Both Rust seat commands refuse every mismatch the removed Python lines refused.
#[test]
fn seat_commands_refuse_every_binding_mismatch() {
    let root = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let binding = json!({"head":head,"key":"demo:TEST","seat_run":"run-1"});
    let directory = root.path().join("seat");
    fs::create_dir(&directory).unwrap();
    fs::write(
        directory.join("record.json"),
        json!({"item_key":"demo:TEST","request":{"verdict_binding":binding}}).to_string(),
    )
    .unwrap();
    let dir = directory.to_str().unwrap();
    let url = "http://127.0.0.1:0";
    let saved = |key: &str, input: Value| {
        seat_answer(root.path(), &["saved-seat-order", dir, key, url], input)
    };
    assert_eq!(
        saved("demo:TEST", json!({"payload":{"binding":binding}})),
        "false"
    );
    let moved = json!({"head":head,"key":"demo:TEST","seat_run":"run-2"});
    for (key, input) in [
        ("demo:TEST", json!({"payload":{}})),
        ("demo:TEST", json!({"payload":{"binding":null}})),
        ("demo:TEST", json!({"payload":{"binding":"text"}})),
        ("demo:TEST", json!({"payload":{"binding":["list"]}})),
        ("demo:TEST", json!({"payload":{"binding":moved}})),
        ("demo:OTHER", json!({"payload":{"binding":binding}})),
        ("demo:TEST", json!("not an object")),
    ] {
        assert_eq!(saved(key, input.clone()), "true", "{key} {input}");
    }
    let ready = |key: &str, head: &str, run: &str, input: Value| {
        seat_answer(
            root.path(),
            &["ready-seat-order", dir, key, url, head, run],
            input,
        )
    };
    assert_eq!(
        ready("demo:TEST", &head, "run-1", json!({"binding":binding})),
        "false"
    );
    let other = "b".repeat(40);
    let extra = json!({"head":head,"key":"demo:TEST","seat_run":"run-1","extra":1});
    for (key, at, run, input) in [
        ("demo:TEST", head.as_str(), "run-1", json!({})),
        ("demo:TEST", head.as_str(), "run-1", json!({"binding":null})),
        (
            "demo:TEST",
            head.as_str(),
            "run-1",
            json!({"binding":"text"}),
        ),
        (
            "demo:TEST",
            head.as_str(),
            "run-1",
            json!({"binding":["list"]}),
        ),
        (
            "demo:TEST",
            other.as_str(),
            "run-1",
            json!({"binding":binding}),
        ),
        (
            "demo:OTHER",
            head.as_str(),
            "run-1",
            json!({"binding":binding}),
        ),
        (
            "demo:TEST",
            head.as_str(),
            "run-2",
            json!({"binding":binding}),
        ),
        (
            "demo:TEST",
            head.as_str(),
            "run-1",
            json!({"binding":extra}),
        ),
    ] {
        assert_eq!(
            ready(key, at, run, input.clone()),
            "true",
            "{key} {at} {run} {input}"
        );
    }
}

/// A missing or failing `plangraph` ends a saved delivery in a refusal before any send.
#[cfg(unix)]
#[test]
fn saved_delivery_stops_when_the_plangraph_command_is_missing_or_fails() {
    let root = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let binding = json!({"head":head,"round":3});
    let directory = root.path().join("seat");
    fs::create_dir(&directory).unwrap();
    fs::write(
        directory.join("record.json"),
        json!({"item_key":"demo:TEST","request":{"verdict_binding":binding}}).to_string(),
    )
    .unwrap();
    fs::write(
        directory.join("verdict.payload.json"),
        json!({"family":"openai","payload":{"key":"demo:TEST","binding":binding,"ok":false}})
            .to_string(),
    )
    .unwrap();
    let python = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("python3"))
        .find(|path| path.is_file())
        .unwrap();
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let run = |path: &Path| {
        Command::new(&python)
            .env_clear()
            .env("PATH", path)
            .env("HOME", root.path())
            .env("PYTHONPATH", manifest.join("../../src"))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .arg(manifest.join("../../tools/seat_verdict.py"))
            .args([
                "--head",
                &head,
                "--key",
                "demo:TEST",
                "--writer-family",
                "anthropic",
            ])
            .arg("--seat-dir")
            .arg(&directory)
            .arg("--token-dir")
            .arg(root.path().join("deliberately-absent"))
            .args(["--url", "http://127.0.0.1:0"])
            .output()
            .unwrap()
    };
    let empty = root.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let missing = run(&empty);
    assert_eq!(missing.status.code(), Some(2), "{missing:?}");
    let failing = root.path().join("failing");
    fs::create_dir(&failing).unwrap();
    pg_worker_core::executable_test_support::write_ready_executable(
        failing.join("plangraph"),
        fs::read("/bin/false").unwrap(),
    );
    let failed = run(&failing);
    assert!(!failed.status.success(), "{failed:?}");
    for output in [missing, failed] {
        assert!(output.stdout.is_empty(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains("send failed"), "{stderr}");
    }
}
