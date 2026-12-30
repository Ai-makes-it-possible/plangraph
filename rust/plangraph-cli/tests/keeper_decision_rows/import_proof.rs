//! Import refusals across protected commits and overlapping requests.
use super::cutover::GRANT;
use super::*;

#[path = "../../src/land/go_publish_https_origin.rs"]
mod https_origin;

/// The daemon independently fetches and reads reservations from a private Git origin.
#[test]
fn daemon_import_reads_reservations_from_private_https_origin() {
    if keeper_postgres::command().is_none() {
        return;
    }
    let (root, head) = log_repo(HEADER.as_bytes());
    let directory = root.path();
    let repo = directory.join("data");
    let bare = directory.join("fixture.git");
    fs::rename(directory.join("origin.git"), &bare).unwrap();
    git(&bare, &["update-ref", "refs/decision-ids/D-9150", &head]);
    let origin = https_origin::Origin::start(directory);
    git(&repo, &["remote", "set-url", "origin", &origin.url]);
    git(
        &repo,
        &[
            "config",
            "--local",
            "http.sslCAInfo",
            directory.join("fixture.crt").to_str().unwrap(),
        ],
    );
    let login = directory.join("fixture-login");
    let (_, host) = origin.url.split_once("://").unwrap();
    fs::write(
        &login,
        format!("https://fixture-user:fixture-password@{host}\n"),
    )
    .unwrap();
    git(&repo, &["config", "--local", "credential.helper", ""]);
    git(
        &repo,
        &[
            "config",
            "--local",
            "--add",
            "credential.helper",
            &format!("store --file='{}'", login.display()),
        ],
    );

    // Send directly to the daemon, with a floor below the reservation only it can observe.
    let keeper = ledger(directory, "log", None).expect("managed PostgreSQL fixture");
    let request = stage(&keeper, &head, HEADER);
    assert_eq!(request["next_id"], 9001);
    let receipt = keeper.json("decision_import", Some(request));
    assert_eq!(receipt["next_id"], 9151);
    assert_eq!(keeper.json("decision_document", None)["document"], HEADER);
}

/// Close the route itself for both import roles so no client-side preview can supply proof.
pub(super) fn reject_unverified_imports() {
    let old = format!("{HEADER}| D-16 | demo | Stale | fixture | |\n");
    let (root, stale) = log_repo(old.as_bytes());
    let log = format!("{HEADER}{GRANT}");
    let repo = root.path().join("data");
    let bare = root.path().join("origin.git");
    // Publish from another clone so the daemon's tracking ref still names the stale commit.
    let writer = root.path().join("writer");
    git(
        root.path(),
        &["clone", "-q", "--branch", "main", "origin.git", "writer"],
    );
    fs::write(writer.join(DECISIONS_LOG), &log).unwrap();
    git(&writer, &["commit", "-qam", "fresh main"]);
    git(&writer, &["push", "-q", "origin", "main"]);
    let head = git(&writer, &["rev-parse", "HEAD"]);
    assert_eq!(
        git(&repo, &["rev-parse", "refs/remotes/origin/main"]),
        stale
    );
    let Some(keeper) = ledger(root.path(), "log", None) else {
        return;
    };
    let token = keeper.add_principal("fixture-importer", "l1", "demo,other");
    let initial = keeper.json("decision_document", None);
    let forged = format!("{HEADER}| D-40 | demo | CLOSE demo:ITEM | operator | |\n");
    let other = stage(&keeper, &head, &forged);
    let stale_close = stage(&keeper, &stale, &old);
    let actual = stage(&keeper, &head, &log);
    let mut forged_commit = actual.clone();
    // The blob is correctly hashed, but the commit exists only in the writer clone.
    git(&writer, &["commit", "--allow-empty", "-qm", "unmerged"]);
    forged_commit["commit_sha"] = json!(git(&writer, &["rev-parse", "HEAD"]));
    let post = |body: &Value, l1| {
        if l1 {
            keeper.call_as("decision_import", Some(body), None, &token)
        } else {
            keeper.call("decision_import", Some(body), None, false)
        }
    };
    for rejected in [&stale_close, &other, &forged_commit] {
        for l1 in [true, false] {
            let mut response = post(rejected, l1);
            assert_eq!(response.status(), 403);
            let reply: Value = response.body_mut().read_json().unwrap();
            assert!(
                reply["msg"]
                    .as_str()
                    .unwrap()
                    .contains("freshly fetched tip"),
                "{reply}"
            );
        }
    }
    assert_eq!(keeper.json("decision_document", None), initial);
    let mut response = post(&actual, true);
    assert_eq!(response.status(), 200);
    let receipt: Value = response.body_mut().read_json().unwrap();
    let published = keeper.json("decision_document", None);
    assert_eq!(published["import_id"], receipt["import_id"]);
    assert_eq!(published["document"], log);

    for unavailable in ["ref", "remote"] {
        if unavailable == "ref" {
            git(&bare, &["update-ref", "-d", "refs/heads/main"]);
        } else {
            git(&bare, &["update-ref", "refs/heads/main", &head]);
            fs::rename(&bare, root.path().join("offline")).unwrap();
        }
        for l1 in [true, false] {
            let mut response = post(&actual, l1);
            assert_eq!(response.status(), 403);
            let reply: Value = response.body_mut().read_json().unwrap();
            assert!(
                reply["msg"].as_str().unwrap().contains("proof unavailable"),
                "{reply}"
            );
        }
        assert_eq!(keeper.json("decision_document", None), published);
        assert_eq!(
            keeper.json("decision_document?since=0", None)["rows"],
            json!([])
        );
    }
}

/// Two authenticated closes overlap during Git I/O and only the newer receipt publishes.
pub(super) fn refuse_overlapping_import() {
    use std::time::{Duration, Instant};
    let (root, head) = log_repo(HEADER.as_bytes());
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let mark = root.path().join("hold");
    let held = root.path().join("held");
    let git =
        pg_worker_core::env_check::find_cli("git", std::env::var_os("PATH").as_deref()).unwrap();
    pg_worker_core::executable_test_support::write_private_executable(
        bin.join("git"),
        format!("#!/bin/sh\ncase \" $* \" in\n*' fetch '*) if mv '{mark}' '{held}' 2>/dev/null; then\n  '{git}' \"$@\" || exit $?\n  touch '{held}.ready'\n  i=0\n  while [ -e '{held}' ] && [ \"$i\" -lt 250 ]; do sleep .02; i=$((i+1)); done\n  exit 0\nfi;;\nesac\nexec '{git}' \"$@\"\n",
            mark = mark.display(), held = held.display(), git = git.display()),
    );
    let Some(result) = prepared_ledger(root.path(), "log", None, Some(bin), |_| {}) else {
        return;
    };
    let keeper = result.unwrap();
    let request = stage(&keeper, &head, HEADER);
    fs::write(mark, "").unwrap();
    let post = keeper.poster();
    let older = std::thread::spawn(move || post("decision_import", request));
    let deadline = Instant::now() + Duration::from_secs(4);
    while !held.with_extension("ready").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let fresh = format!("{HEADER}{GRANT}");
    let new_head = protect(root.path(), &fresh);
    let newer = keeper.json("decision_import", Some(stage(&keeper, &new_head, &fresh)));
    fs::remove_file(held).unwrap();
    let (code, reply) = older.join().unwrap();
    assert_eq!(code, 409, "{reply}");
    assert!(reply["msg"]
        .as_str()
        .unwrap()
        .contains("changed while reading protected main"));
    let document = keeper.json("decision_document", None);
    assert_eq!(document["import_id"], newer["import_id"]);
    assert_eq!(document["document"], fresh);
    assert_eq!(document["seq"], 0);
}
