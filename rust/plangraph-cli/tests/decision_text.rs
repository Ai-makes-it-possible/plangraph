use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener},
    path::Path,
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};

const LOG: &str = "router/docs/decisions-log.md";
const ROW: &str = "| D-42 | demo |  original  | router |  \n";
const DOCUMENT: &str = concat!(
    "# Decisions\n\n| id | project | decision | by | why |\n|---|---|---|---|---|\n",
    "| D-45 | demo | Replaces D-40 | router | |\n",
    "| D-43 | demo | Withdraws D-42 | router | |\n",
    "| D-42 | demo |  original  | router |  \n",
    "| D-42b | demo | distinct suffix |\n",
    "| D-41b | demo | historical suffix |\n",
    "~~~\n```\n| D-44 | demo | Withdraws D-41 |\n| D-42 | demo | example only |\n~~~\n",
    "| D-40 | demo | replaced |\n",
    "| D-41 | demo | older |"
);

/// Run the real CLI with isolated site and login settings.
fn cli(home: &Path, settings: &[(&str, &str)], args: &[&str]) -> Output {
    decision_cli(home, settings, &[&["text"][..], args].concat())
}

/// Exercise any decision verb through the installed entry point.
fn decision_cli(home: &Path, settings: &[(&str, &str)], args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home)
        .envs(settings.iter().copied())
        .arg("decision")
        .args(args)
        .output()
        .unwrap()
}

/// Create a local protected remote whose clone has stale tracking and worktree bytes.
fn data_repo(root: &Path, document: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    data_repo_with_log(root, LOG, document)
}

/// Publish the given document at the path configured for this reader.
fn data_repo_with_log(
    root: &Path,
    log: &str,
    document: &str,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let git = |dir: &Path, args: &[&str]| {
        let output = Command::new("git")
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .args([
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {:?}", output.stderr);
    };
    git(root, &["init", "--bare", "origin.git"]);
    git(root, &["init", "-b", "main", "data"]);
    let repo = root.join("data");
    fs::create_dir_all(repo.join(log).parent().unwrap()).unwrap();
    fs::write(repo.join(log), "stale\n").unwrap();
    git(&repo, &["add", log]);
    git(&repo, &["commit", "-m", "stale"]);
    git(&repo, &["remote", "add", "origin", "../origin.git"]);
    git(&repo, &["push", "origin", "main"]);
    git(
        &repo,
        &["clone", "-b", "main", "../origin.git", "../reader"],
    );
    fs::write(repo.join(log), document).unwrap();
    git(&repo, &["commit", "-am", "protected bytes"]);
    git(&repo, &["push", "origin", "main"]);
    (root.join("reader"), root.join("origin.git"))
}

/// Run the CLI against the selected Keeper endpoint.
fn keeper_cli(root: &Path, url: &str, args: &[&str]) -> Output {
    keeper_decision_cli(root, url, &[&["text"][..], args].concat())
}

/// Run any decision verb with a disposable Keeper configuration.
fn keeper_decision_cli(root: &Path, url: &str, args: &[&str]) -> Output {
    let token = root.join("token");
    let site = root.join("site.toml");
    fs::write(&token, "fixture-token").unwrap();
    fs::write(&site, "[keeper]\ndecision_source = \"keeper\"\n").unwrap();
    decision_cli(
        root,
        &[
            ("PG_URL", url),
            ("PG_TOKEN_FILE", token.to_str().unwrap()),
            ("PLANGRAPH_SITE_CONFIG", site.to_str().unwrap()),
        ],
        args,
    )
}

/// Serve one isolated response to the real client's document route.
fn keeper(root: &Path, response: Value, args: &[&str]) -> Output {
    keeper_reply(root, response, &[&["text"][..], args].concat())
}

/// Respond to a decision command's one read of the Keeper document.
fn keeper_reply(root: &Path, response: Value, args: &[&str]) -> Output {
    with_keeper_document(response, 1, |url| keeper_decision_cli(root, url, args))
}

fn with_keeper_document<T>(response: Value, reads: usize, run: impl FnOnce(&str) -> T) -> T {
    with_keeper_request("GET /v1/decision_document HTTP/1.1", response, reads, run)
}

fn with_keeper_request<T>(
    request: &'static str,
    response: Value,
    reads: usize,
    run: impl FnOnce(&str) -> T,
) -> T {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for _ in 0..reads {
            let end = Instant::now() + Duration::from_secs(20);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < end, "no decision document request");
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(20)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), request);
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
            }
            let body = response.to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let output = run(&url);
    server.join().unwrap();
    output
}

/// Fixture for a view with explicit visibility information.
fn document(text: &str, partial: bool) -> Value {
    json!({"source":"keeper", "document":text, "partial":partial, "withheld":0})
}

/// Check the failure never emits any of the requested bytes.
fn refused(output: Output, reason: &str) {
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains(reason), "{stderr}");
}

const ROW_CASES: &[(&[&str], &str)] = &[
    (&[], DOCUMENT),
    (&["D-42", "D-42"], ROW),
    (
        &["D-41b", "D-42"],
        concat!(
            "| D-42 | demo |  original  | router |  \n",
            "| D-41b | demo | historical suffix |\n"
        ),
    ),
    (&["D-41"], "| D-41 | demo | older |"),
    (&["D-042b"], "| D-42b | demo | distinct suffix |\n"),
    (
        &["D-040", "D-42", "D-042"],
        concat!(
            "| D-42 | demo |  original  | router |  \n",
            "| D-40 | demo | replaced |\n"
        ),
    ),
];

/// Selected retired rows retain their stdout bytes and name the retiring row on stderr.
fn selected_result(output: Output, ids: &[&str], expected: &str) {
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, expected.as_bytes());
    let stderr = String::from_utf8(output.stderr).unwrap();
    let mut warnings: Vec<_> = stderr.lines().collect();
    warnings.sort_unstable();
    let mut expected = Vec::new();
    if ids.contains(&"D-040") {
        expected.push("decision: D-40 is withdrawn or superseded by D-45");
    }
    if ids.contains(&"D-42") {
        expected.push("decision: D-42 is withdrawn or superseded by D-43");
    }
    assert_eq!(warnings, expected);
}

/// Read exact origin bytes, including an original row named by a withdrawal.
#[test]
fn origin_preserves_exact_document_and_selected_rows() {
    let root = tempfile::tempdir().unwrap();
    let (repo, _) = data_repo(root.path(), DOCUMENT);
    let path = repo.to_str().unwrap();
    for &(ids, expected) in ROW_CASES {
        let args = [&["--data-repo", path][..], ids].concat();
        selected_result(cli(root.path(), &[], &args), ids, expected);
    }
    let log = cli(root.path(), &[("PLANGRAPH_DATA_REPO", path)], &[]);
    assert!(log.status.success(), "{log:?}");
    assert_eq!(log.stdout, DOCUMENT.as_bytes());
}

/// Check the same exact byte expectations through the real Keeper document client.
#[test]
fn keeper_preserves_exact_document_and_selected_rows() {
    let root = tempfile::tempdir().unwrap();
    for &(ids, expected) in ROW_CASES {
        selected_result(
            keeper(root.path(), document(DOCUMENT, false), ids),
            ids,
            expected,
        );
    }
}

/// A missing requested ID reports its name even when another row exists.
#[test]
fn missing_id_refuses_without_printing_matching_rows() {
    let root = tempfile::tempdir().unwrap();
    let (repo, _) = data_repo(root.path(), DOCUMENT);
    let ids = ["D-42", "D-999"];
    let args = [&["--data-repo", repo.to_str().unwrap()][..], &ids].concat();
    refused(cli(root.path(), &[], &args), "D-999");
}

/// A Keeper response also refuses a missing ID before emitting matching rows.
#[test]
fn missing_keeper_id_refuses_without_printing_matching_rows() {
    let root = tempfile::tempdir().unwrap();
    refused(
        keeper(root.path(), document(DOCUMENT, false), &["D-42", "D-999"]),
        "D-999",
    );
}

/// A partial or empty source never counts as a complete document.
#[test]
fn incomplete_keeper_document_refuses_without_output() {
    let root = tempfile::tempdir().unwrap();
    refused(
        keeper(root.path(), document(DOCUMENT, true), &[]),
        "partial",
    );
    refused(keeper(root.path(), document("", false), &[]), "empty");
}

/// An exact lookup cannot choose between repeated IDs in the source.
#[test]
fn ambiguous_id_refuses_without_output() {
    for duplicate in [ROW.to_owned(), ROW.replace("D-42", "D-042")] {
        let root = tempfile::tempdir().unwrap();
        let text = format!("{ROW}{duplicate}");
        let (repo, _) = data_repo(root.path(), &text);
        refused(
            cli(
                root.path(),
                &[],
                &["--data-repo", repo.to_str().unwrap(), "D-42"],
            ),
            "decision D-42 is ambiguous",
        );
    }
}

/// Neither authority falls back to a locally available stale document.
#[test]
fn unreachable_sources_refuse_without_output() {
    let root = tempfile::tempdir().unwrap();
    let (repo, origin) = data_repo(root.path(), DOCUMENT);
    fs::rename(origin, root.path().join("offline.git")).unwrap();
    let args = ["--data-repo", repo.to_str().unwrap()];
    refused(cli(root.path(), &[], &args), "data origin");
    refused(
        keeper_cli(root.path(), "http://127.0.0.1:0", &args),
        "Keeper decision source",
    );
}

#[path = "decision_text/spawn_base.rs"]
mod spawn_base;

#[test]
fn exact_decision_lookup_preserves_a_multisegment_storage_row() {
    let row = "| D-42 | demo | First\u{2028}Second | operator | evidence |\n";
    let root = tempfile::tempdir().unwrap();
    let (data, _) = data_repo(root.path(), row);
    let log = cli(
        root.path(),
        &[],
        &["--data-repo", data.to_str().unwrap(), "D-42"],
    );
    assert!(log.status.success(), "{log:?}");
    assert_eq!(log.stdout, row.as_bytes());
    let keeper = keeper(root.path(), document(row, false), &["D-42"]);
    assert!(keeper.status.success(), "{keeper:?}");
    assert_eq!(keeper.stdout, row.as_bytes());
}

#[path = "decision_text/operator.rs"]
mod operator;
