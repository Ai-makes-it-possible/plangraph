use super::transfer::{parts, PART_LIMIT};
use super::*;
use std::fs;

/// X12. A selected Keeper is required for both readers and writers even if a local log exists.
#[test]
fn an_unreachable_keeper_never_falls_back_to_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("token");
    fs::write(&token, "fixture-token").unwrap();
    let env = BTreeMap::from([
        ("PG_URL".into(), "http://127.0.0.1:0".into()),
        ("PG_TOKEN_FILE".into(), token.display().to_string()),
    ]);
    let error = read_document(dir.path(), &env).unwrap_err();
    assert!(error.contains("Keeper decision source"), "{error}");
    let error = write(
        dir.path(),
        &env,
        Source::Keeper,
        ["demo", "writer", "decision", "", "decision"],
        || panic!("Keeper operation tried the Git writer"),
        |_| (),
    )
    .unwrap_err();
    assert!(error.contains("Keeper decision source"), "{error}");
}

/// A multipart transfer counts escaped bytes and preserves the last line delimiter.
#[test]
fn parts_preserve_the_original_bytes() {
    let log = format!("{}tail", "\"\\\t☃\n".repeat(300_000));
    let chunks = parts(&log, &digest(log.as_bytes())).unwrap();
    assert!(chunks.len() > 2);
    for chunk in &chunks {
        assert!(serde_json::to_vec(chunk).unwrap().len() <= PART_LIMIT);
        assert!(chunk.part == chunk.parts || chunk.content.ends_with('\n'));
    }
    assert_eq!(
        chunks
            .into_iter()
            .map(|part| part.content)
            .collect::<String>(),
        log
    );
}

/// Serve ordered JSON replies and expose the effective configuration to a ledger client.
pub(crate) fn with_replies<T>(
    root: &Path,
    replies: &[(&str, Value)],
    run: impl FnOnce(&BTreeMap<String, String>) -> T,
) -> T {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{Ipv4Addr, TcpListener},
        thread,
        time::{Duration, Instant},
    };

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let token = root.join("token");
    let site = root.join("site.toml");
    fs::write(&token, "fixture-token").unwrap();
    fs::write(&site, "[keeper]\ndecision_source = \"keeper\"\n").unwrap();
    let env = BTreeMap::from([
        (
            "PG_URL".into(),
            format!("http://{}", listener.local_addr().unwrap()),
        ),
        ("PG_TOKEN_FILE".into(), token.display().to_string()),
        ("PLANGRAPH_SITE_CONFIG".into(), site.display().to_string()),
    ]);
    thread::scope(|scope| {
        let server = scope.spawn(move || {
            for (request, body) in replies {
                let deadline = Instant::now() + Duration::from_secs(3);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "missing request {request}");
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("{error}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line.trim_end(), format!("{request} HTTP/1.1"));
                let mut length = 0;
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse().unwrap();
                        }
                    }
                }
                reader.read_exact(&mut vec![0; length]).unwrap();
                let body = body.to_string();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let result = run(&env);
        server.join().unwrap();
        result
    })
}

/// A filtered document can omit table structure even when no decision rows were withheld.
#[test]
fn authority_and_full_export_refuse_a_partial_document_with_zero_withheld() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("export.md");
    fs::write(&output, "original").unwrap();
    let reply = json!({
        "source":"keeper", "partial":true, "withheld":0, "import_id":1, "document":""
    });
    let request = "GET /v1/decision_document";
    with_replies(
        dir.path(),
        &[
            (request, reply.clone()),
            (request, reply.clone()),
            (request, reply),
        ],
        |env| {
            assert!(read_document(dir.path(), env)
                .unwrap_err()
                .contains("document is partial"));
            let mut args = vec!["--out".into(), output.display().to_string()];
            assert!(transfer::export(env, &args)
                .unwrap_err()
                .contains("0 decision rows withheld"));
            assert_eq!(fs::read_to_string(&output).unwrap(), "original");
            args.push("--partial".into());
            transfer::export(env, &args).unwrap();
            assert_eq!(fs::read(&output).unwrap(), b"");
        },
    );
}

/// An uninitialized Keeper cannot replace an existing rollback export.
#[test]
fn export_refuses_a_keeper_without_an_import() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("export.md");
    fs::write(&output, "original").unwrap();
    with_replies(
        dir.path(),
        &[(
            "GET /v1/decision_document",
            json!({
                "source":"log", "partial":false, "withheld":0, "import_id":null, "document":""
            }),
        )],
        |env| {
            let args = ["--out".into(), output.display().to_string()];
            assert_eq!(
                transfer::export(env, &args).unwrap_err(),
                "Keeper has no decision import to export"
            );
            assert_eq!(fs::read_to_string(&output).unwrap(), "original");
        },
    );
}

/// A finish retry confirms the same evidence with an earlier time and rejects changed evidence.
#[test]
fn write_confirms_a_finished_go_from_another_minute_only_with_the_same_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let merge = "b".repeat(40);
    let go = |minute, run| {
        format!(
        "({minute}Z, date -u) GO #7 GO-HEAD {head} merged as {merge} (CI {run} green) GO-KEYS [demo:ITEM]"
    )
    };
    for (run, succeeds) in [(8, true), (9, false)] {
        let line = format!("| D-42 | demo | {} | router | evidence |", go("09:00", run));
        with_replies(
            dir.path(),
            &[
                (
                    "GET /v1/decision_document?head=1",
                    json!({"source":"keeper","partial":false,"withheld":0}),
                ),
                ("POST /v1/decision_rows", json!({"id":42,"seq":8})),
                (
                    "GET /v1/decision_document?since=7",
                    json!({
                        "source":"keeper","partial":false,"withheld":0,"seq":8,"rows":[{"seq":8,"line":line}]
                    }),
                ),
            ],
            |env| {
                let result = write(
                    dir.path(),
                    env,
                    Source::Keeper,
                    ["demo", "router", &go("09:01", 8), "evidence", "go"],
                    || panic!("Keeper write delegated to Git"),
                    |saved| (saved.id, saved.seq),
                );
                if succeeds {
                    assert_eq!(result.unwrap(), (42, 8));
                } else {
                    assert!(result.unwrap_err().contains("could not confirm D-42"));
                }
            },
        );
    }
}

/// X11. The decision command and the GO writer confirm Keeper rows without changing remote refs.
#[test]
fn record_and_go_rows_push_nothing_with_the_keeper_source() {
    use pg_worker_core::git_test_support::command;
    let root = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = command(root.path()).args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        output.stdout
    };
    git(&["init", "-qb", "main"]);
    git(&["init", "-q", "--bare", "origin.git"]);
    git(&["commit", "--allow-empty", "-qm", "fixture"]);
    git(&["remote", "add", "origin", "origin.git"]);
    git(&["push", "-q", "origin", "main"]);
    let before = git(&["ls-remote", "origin"]);
    assert!(!before.is_empty());
    let decision = "A Keeper decision.";
    let go = format!("GO #8 GO-HEAD {} GO-KEYS [demo:ITEM]", "a".repeat(40));
    let response = |seq, line| {
        json!({
            "source":"keeper","partial":false,"withheld":0,"seq":seq,"rows":[{"seq":seq,"line":line}]
        })
    };
    with_replies(
        root.path(),
        &[
            (
                "GET /v1/decision_document?head=1",
                json!({"source":"keeper","partial":false,"withheld":0}),
            ),
            ("POST /v1/decision_rows", json!({"id":42,"seq":1})),
            (
                "GET /v1/decision_document?since=0",
                response(
                    1,
                    format!("| D-42 | demo | {decision} | writer | fixture |"),
                ),
            ),
            (
                "GET /v1/decision_document?head=1",
                json!({"source":"keeper","partial":false,"withheld":0}),
            ),
            ("POST /v1/decision_rows", json!({"id":43,"seq":2})),
            (
                "GET /v1/decision_document?since=1",
                // The daemon's row formatter puts one space on either side of the empty why cell.
                response(2, format!("| D-43 | demo | {go} | writer |  |")),
            ),
        ],
        |env| {
            let args = [
                "record",
                "--data-repo",
                root.path().to_str().unwrap(),
                "--project",
                "demo",
                "--by",
                "writer",
                "--text",
                decision,
                "--why",
                "fixture",
            ];
            assert_eq!(
                crate::decision_record::run(env, &args.map(str::to_owned)),
                0
            );
            let recorded =
                crate::land::finish::data::record_go(root.path(), env, "demo", "writer", &go)
                    .unwrap();
            assert_eq!((recorded.id, recorded.seq), (43, 2));
        },
    );
    assert_eq!(git(&["ls-remote", "origin"]), before);
}

/// X16. The selected ledger exposes the withdrawal and rejects a partial authority document.
#[cfg(unix)]
#[test]
fn a_withdrawn_grant_in_the_table_starts_no_writer() {
    use crate::keeper_policy::refresh_preview::decision_row::read_text;
    let python = crate::test_python::command();
    const CHILD: &str = "PG_TEST_DECISION_GRANT_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        crate::test_python::copy_command_env(&python, &mut child);
        let output = child
            .env(CHILD, "1")
            .args([
                "--exact",
                "decision_ledger::tests::a_withdrawn_grant_in_the_table_starts_no_writer",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed;"),
            "{output:?}"
        );
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let grant = format!(
        "| D-42 | demo | Feeder-Live: fixture {} | router | |",
        "a".repeat(40)
    );
    let withdrawal = "| D-43 | demo | withdraws D-42 | router | |";
    let doc = format!("{withdrawal}\n{grant}\n");
    with_replies(
        root.path(),
        &[
            (
                "GET /v1/decision_document",
                json!({"source":"keeper","partial":false,"withheld":0,"document":doc}),
            ),
            (
                "GET /v1/decision_document?since=8",
                json!({"source":"keeper","partial":false,"seq":9,"withheld":0,
            "rows":[{"seq":9,"line":withdrawal}]}),
            ),
            (
                "GET /v1/decision_document",
                json!({"source":"keeper","partial":true,"withheld":1,"document":grant}),
            ),
        ],
        |env| {
            let document = read_document(root.path(), env).unwrap();
            assert_eq!(
                read_text(Some(python.get_program().into()), &document, "D-42"),
                json!({"held":"decision_withdrawn"})
            );
            let client = login(root.path(), env).unwrap().0;
            let events = read_response(&client, "?since=8", "fixture", true).unwrap();
            assert_eq!(events["rows"], json!([{"seq":9,"line":withdrawal}]));
            assert!(read_document(root.path(), env)
                .unwrap_err()
                .contains("document is partial"));
        },
    );
}
