#[path = "live_page_contract/undelivered.rs"]
mod undelivered;
use pg_worker_core::host_command::{capture, output};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command, time::Duration};

const LIMIT: Duration = Duration::from_secs(15);

/// Configure a command with the isolated deployment's paths.
fn deployment<'a>(command: &'a mut Command, root: &Path) -> &'a mut Command {
    command
        .env("PLANGRAPH_LIVE_TREE", root.join("live tree"))
        .env("PLANGRAPH_OUT", root.join("served pages"))
        .env("PLANGRAPH_STATE", root.join("state/ledger.json"))
        .env("PLANGRAPH_REPO", "owner/repo")
        .env("PLANGRAPH_GH_TOKEN_FILE", root.join("github-token"))
        .env_remove("PLANGRAPH_ALERT_CMD")
        .env_remove("PG_TOKEN_FILE")
        .env_remove("PLANGRAPH_WEB_MAIN")
        .env_remove("PLANGRAPH_WEB_GROUPS")
        .env("HOME", root.join("test home"))
}

/// Publish a staged page under the strictest common umask.
#[cfg(unix)]
fn publish_under_umask(root: &Path, main: &str) -> std::process::Output {
    fs::write(root.join("staged.html"), "<html>page</html>").unwrap();
    let mut shell = Command::new("sh");
    let command = deployment(&mut shell, root)
        .args(["-c", r#"umask 077 && exec "$0" "$@""#])
        .arg(env!("CARGO_BIN_EXE_plangraph"))
        .args(["live-page", "publish", "--page"])
        .arg(root.join("staged.html"))
        .env("PLANGRAPH_WEB_MAIN", main);
    capture(command, LIMIT).unwrap()
}

/// The exported libraries and the served folder that publication needs.
#[cfg(unix)]
fn publication(root: &Path) {
    fs::create_dir(root.join("served pages")).unwrap();
    for library in pg_page_check::GRAPH_LIBRARIES {
        for (source, name) in library.files() {
            let original = root.join("state/render-tree").join(source);
            fs::create_dir_all(original.parent().unwrap()).unwrap();
            fs::write(original, name).unwrap();
        }
    }
}

/// The web server reads the release whatever the umask of the service is.
#[cfg(unix)]
#[test]
fn publish_makes_a_readable_release_under_a_strict_umask() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = pg_page_check::Scratch::new().unwrap();
    let root = scratch.path();
    publication(root);
    let result = publish_under_umask(root, "old");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let site = root.join("served pages/site");
    for (path, mode) in [
        ("", 0o755),
        ("releases", 0o755),
        ("current", 0o755),
        ("current/lib", 0o755),
        ("current/index.html", 0o644),
    ] {
        let found = fs::metadata(site.join(path)).unwrap().permissions().mode();
        assert_eq!(found & 0o777, mode, "{path}");
    }
}

/// A bad setting writes nothing; a fault in the release folder still publishes the old file.
#[cfg(unix)]
#[test]
fn publish_keeps_the_old_way_independent_of_the_release_folder() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let root = scratch.path();
    publication(root);
    let page = root.join("served pages/plan-cdn.html");

    let refused = publish_under_umask(root, "both");
    assert_eq!(refused.status.code(), Some(2));
    assert!(!page.exists());
    assert!(!root.join("served pages/site").exists());

    fs::write(root.join("served pages/site"), "not a folder").unwrap();
    let failed = publish_under_umask(root, "old");
    assert_eq!(failed.status.code(), Some(1));
    assert_eq!(fs::read_to_string(&page).unwrap(), "<html>page</html>");
    assert!(String::from_utf8_lossy(&failed.stderr).contains("web release failed"));
}

/// Issue a live-page CLI operation with an isolated deployment configuration.
fn cli(root: &Path, args: &[&str]) -> std::process::Output {
    capture(
        deployment(
            Command::new(env!("CARGO_BIN_EXE_plangraph"))
                .arg("live-page")
                .args(args),
            root,
        ),
        LIMIT,
    )
    .unwrap()
}

/// Run fixture Git with a bounded command and an explicit repository.
fn git(root: &Path, args: &[&str]) -> String {
    String::from_utf8(
        output(
            Command::new("git")
                .arg("-C")
                .arg(root.join("live tree"))
                .args(args)
                .env("GIT_AUTHOR_NAME", "Fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
                .env("GIT_COMMITTER_NAME", "Fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid"),
            LIMIT,
        )
        .unwrap(),
    )
    .unwrap()
    .trim()
    .to_owned()
}

/// Parse the command's one-line machine-readable response.
fn only_json_line(bytes: &[u8]) -> Value {
    let text = std::str::from_utf8(bytes).unwrap();
    assert_eq!(text.lines().count(), 1);
    serde_json::from_str(text).unwrap()
}

/// Exercise CLI stdout, exit status and the verified commit handoff with real Git.
#[test]
fn live_page_cli_keeps_one_line_protocol_and_verified_handoff() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let root = scratch.path();
    let tree = root.join("live tree");
    let out = root.join("served pages");
    fs::create_dir(&tree).unwrap();
    fs::create_dir(&out).unwrap();
    git(root, &["init", "--quiet"]);
    fs::write(tree.join("file"), "committed content").unwrap();
    git(root, &["add", "file"]);
    git(
        root,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ],
    );
    let head = git(root, &["rev-parse", "HEAD"]);
    let unchecked = cli(root, &["export"]);
    assert_eq!(unchecked.status.code(), Some(3));
    assert!(unchecked.stdout.is_empty());
    assert_eq!(only_json_line(&unchecked.stderr)["status"], "unverified");

    let follow = cli(root, &["follow"]);
    assert!(follow.status.success());
    assert_eq!(
        only_json_line(&follow.stdout),
        json!({"action":"kept","reason":"no_token","sha":null})
    );

    fs::write(
        root.join("state/ledger.json"),
        json!({"green_sha":head,"green_since":100}).to_string(),
    )
    .unwrap();
    let exported = cli(root, &["export"]);
    assert!(exported.status.success());
    assert_eq!(
        String::from_utf8(exported.stdout).unwrap(),
        format!("{}\n", &head[..10])
    );
    assert_eq!(
        fs::read_to_string(root.join("state/render-tree/file")).unwrap(),
        "committed content"
    );

    fs::write(
        out.join("plan-cdn.html"),
        format!(r#"<meta name="plangraph-build" content="{}">"#, &head[..10]),
    )
    .unwrap();
    let check = cli(root, &["check"]);
    assert!(check.status.success());
    assert_eq!(only_json_line(&check.stdout)["status"], "ok");
}

/// A configuration refusal reports the environment name and exits with status 2.
#[test]
fn live_page_cli_refuses_bad_configuration_with_no_stdout() {
    let result = capture(
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["live-page", "follow"])
            .env_clear(),
        LIMIT,
    )
    .unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
    assert_eq!(
        String::from_utf8(result.stderr).unwrap().trim(),
        "live-page: PLANGRAPH_OUT is not set"
    );
}

/// No handler still produces a journal alert, and state errors keep the JSON contract.
#[test]
fn live_page_cli_reports_state_errors_and_stderr_alerts() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let root = scratch.path();
    fs::create_dir(root.join("state")).unwrap();
    fs::write(
        root.join("state/ledger.json"),
        json!({"green_sha":"1111111111111111111111111111111111111111","green_since":1}).to_string(),
    )
    .unwrap();
    let check = cli(root, &["check"]);
    assert!(check.status.success());
    assert_eq!(only_json_line(&check.stdout)["status"], "alerted");
    assert!(String::from_utf8(check.stderr)
        .unwrap()
        .starts_with("plangraph page stale:"));
    fs::remove_file(root.join("state/ledger.json.plangraph-lock")).unwrap();
    fs::create_dir(root.join("state/ledger.json.plangraph-lock")).unwrap();
    for (verb, key) in [("follow", "reason"), ("check", "status")] {
        let failed = cli(root, &[verb]);
        assert!(failed.status.success());
        assert_eq!(only_json_line(&failed.stdout)[key], "error");
        assert!(String::from_utf8(failed.stderr)
            .unwrap()
            .contains("state operation failed"));
    }
}

/// An overdue follow with no Keeper credential writes its delivery failure to the journal.
#[test]
fn live_page_cli_reports_failed_incident_delivery() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let root = scratch.path();
    let head = "1111111111111111111111111111111111111111";
    fs::create_dir(root.join("state")).unwrap();
    fs::write(
        root.join("state/ledger.json"),
        json!({"followed_head":head, "behind_since":1}).to_string(),
    )
    .unwrap();
    let message = format!("plangraph live page follow is stuck on {head} for more than 24 hours without a fresh caught-up comparison with origin/main (stall began at Unix time 1)");
    for alert in [None, Some("false")] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        let run = deployment(command.arg("live-page").arg("follow"), root)
            .env("PG_URL", "http://127.0.0.1:1");
        if let Some(program) = alert {
            run.env("PLANGRAPH_ALERT_CMD", program);
        }
        let failed = capture(run, LIMIT).unwrap();
        assert!(failed.status.success());
        assert_eq!(only_json_line(&failed.stdout)["reason"], "no_token");
        let mut expected = format!("live-page: PG_TOKEN_FILE required; {message}\n");
        if alert.is_some() {
            expected.push_str(&format!("live-page: alert command failed; {message}\n"));
        }
        assert_eq!(String::from_utf8(failed.stderr).unwrap(), expected);
    }
}

/// Drive the real unit script through export, renderer handoff, and in-place publication.
#[test]
fn render_unit_hands_off_exact_export_with_each_state_default() {
    let scratch = pg_page_check::Scratch::new().unwrap();
    let root = scratch.path();
    let tree = root.join("live tree");
    let out = root.join("served pages");
    let home = root.join("test home");
    let xdg = root.join("xdg state");
    fs::create_dir(&tree).unwrap();
    fs::create_dir(&out).unwrap();
    git(root, &["init", "--quiet"]);
    for library in pg_page_check::GRAPH_LIBRARIES {
        for (source, name) in library.files() {
            let original = tree.join(source);
            fs::create_dir_all(original.parent().unwrap()).unwrap();
            fs::write(original, name).unwrap();
        }
    }
    git(root, &["add", "."]);
    git(
        root,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "assets",
        ],
    );
    let head = git(root, &["rev-parse", "HEAD"]);

    let unit = include_str!("../../../deploy/systemd/plangraph-render.service");
    let exec = unit
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart=:/bin/bash -o pipefail -c '"))
        .unwrap();
    let script = exec.rsplit_once("' render ").unwrap().0;
    let page = out.join("plan-cdn.html");
    for state in [Some(root.join("state")), Some(xdg.join("plangraph")), None] {
        let explicit = state.as_ref() == Some(&root.join("state"));
        let from_xdg = state.as_ref() == Some(&xdg.join("plangraph"));
        let state_dir = state.unwrap_or_else(|| home.join(".local/state/plangraph"));
        fs::create_dir_all(&state_dir).unwrap();
        let state_file = state_dir.join(if explicit {
            "ledger.json"
        } else {
            "live-follow.json"
        });
        fs::write(
            &state_file,
            json!({"green_sha":head,"green_since":100}).to_string(),
        )
        .unwrap();
        let mut bash = Command::new("bash");
        let command = deployment(&mut bash, root);
        command.args(["-o", "pipefail", "-c", script, "render", env!("CARGO_BIN_EXE_plangraph")])
            .env("BASH_FUNC_python3%%", r#"() { test "$1" = -P && test "$6" = --out && printf '<html>%s|%s</html>' "$PLANGRAPH_BUILD_SHA" "$PYTHONPATH" > "$7"; }"#)
            .env("HOME", &home)
            .env_remove("XDG_STATE_HOME");
        if !explicit {
            command.env_remove("PLANGRAPH_STATE");
        }
        if from_xdg {
            command.env("XDG_STATE_HOME", &xdg);
        }
        let result = capture(command, LIMIT).unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let exported = state_dir.join("render-tree");
        for library in pg_page_check::GRAPH_LIBRARIES {
            for (source, name) in library.files() {
                assert_eq!(fs::read_to_string(exported.join(source)).unwrap(), name);
            }
        }
        assert_eq!(
            fs::read_to_string(&page).unwrap(),
            format!(
                "<html>{}|{}</html>",
                &head[..10],
                exported.join("src").display()
            )
        );
    }
}
