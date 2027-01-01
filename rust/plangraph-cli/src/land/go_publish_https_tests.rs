//! Exercise decision transfers with a challenge-response Git origin over loopback TLS.
use super::*;
use std::{
    fs,
    net::{Ipv4Addr, TcpListener},
    time::{Duration, Instant},
};

#[path = "go_publish_https_origin.rs"]
mod origin;
use origin::Origin;

const CHILD: &str = "PG_TEST_PRIVATE_DECISIONS";
const HOME: &str = "PG_TEST_PRIVATE_DECISIONS_HOME";
const LOG: &str = "# Decisions\n\n| D-41 | fixture | existing | writer | proof |\n";

/// Commit the pinned input shared by the import and publisher fixtures.
fn log_repo() -> Fx {
    let repo = Fx::new();
    let root = repo.path();
    fs::create_dir_all(root.join("router/docs")).unwrap();
    fs::write(root.join(DECISIONS_LOG), LOG).unwrap();
    g(root, &["add", DECISIONS_LOG]);
    g(root, &["commit", "-qm", "decision log"]);
    repo
}

struct Fixture {
    origin: Origin,
    dir: tempfile::TempDir,
    repo: Fx,
}

impl Fixture {
    /// Give the client a pinned log and reserve an ID that exists only on its HTTPS origin.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = log_repo();
        let root = repo.path();
        let bare = dir.path().join("fixture.git");
        g(
            root,
            &["clone", "-q", "--bare", ".", bare.to_str().unwrap()],
        );
        g(&bare, &["update-ref", "refs/decision-ids/D-80", "HEAD"]);
        let origin = Origin::start(dir.path());
        g(root, &["remote", "add", "origin", &origin.url]);
        fs::write(
            dir.path().join(".gitconfig"),
            "[credential]\n helper = store\n[http]\n sslCAInfo = ~/fixture.crt\n",
        )
        .unwrap();
        Self { dir, repo, origin }
    }

    /// Run command entry points in an isolated process with the fixture's Git HOME.
    fn client(&self, mode: &str, good_login: bool) -> Command {
        let home = self.dir.path();
        let url = self.origin.url.replace("https://", "https://fixture-user:");
        let (prefix, rest) = url.split_at("https://fixture-user:".len());
        let password = if good_login {
            "fixture-password"
        } else {
            "rejected-password"
        };
        fs::write(
            home.join(".git-credentials"),
            format!("{prefix}{password}@{rest}\n"),
        )
        .unwrap();
        child(home, self.repo.path(), mode)
    }
}

/// Give each child an independent Git and application environment.
fn child(home: &Path, repo: &Path, mode: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("NO_PROXY", "*")
        .env(CHILD, mode)
        .env(HOME, home)
        .current_dir(repo)
        .args([
            "--ignored",
            "--exact",
            "land::go_publish::tests::https::private_decision_command_child",
            "--nocapture",
        ]);
    cmd
}

/// Require the named child test to run, and retain both output streams for assertions.
fn output(command: &mut Command) -> String {
    let result =
        pg_worker_core::host_command::capture_with_environment(command, Duration::from_secs(65))
            .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(result.status.success(), "{text}");
    assert!(text.contains("running 1 test"), "{text}");
    text
}

/// Preview and apply use the same authenticated reservation floor.
#[test]
fn private_decision_import_preview_and_apply() {
    let fx = Fixture::new();
    let mut preview = fx.client("preview", true);
    assert!(output(&mut preview).contains("\"next_id\":81"));
    let gh = fx.dir.path().join("gh");
    let executable = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|path| path.join("true"))
        .find(|path| path.is_file())
        .unwrap();
    std::os::unix::fs::symlink(executable, gh).unwrap();
    let mut apply = fx.client("apply", true);
    let mut paths = vec![fx.dir.path().to_owned()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    apply.env("PATH", std::env::join_paths(paths).unwrap());
    assert!(output(&mut apply).contains("\"import_id\":1"));
}

/// Reject a wrong password without emitting a prompt, remote URL or either credential.
#[test]
fn private_decision_rejects_wrong_login_without_disclosing_it() {
    let fx = Fixture::new();
    let text = output(&mut fx.client("wrong", false));
    assert!(text.contains("login was refused"), "{text}");
    for private in [
        "Password for",
        "Username for",
        "fixture-user",
        "rejected-password",
        &fx.origin.url,
    ] {
        assert!(!text.contains(private), "{text}");
    }
}

/// An inherited Git directory and index cannot redirect the import to a different origin.
#[test]
fn private_decision_import_ignores_inherited_repository_overrides() {
    let fx = Fixture::new();
    let other = Fx::new();
    let mut cmd = fx.client("preview", true);
    cmd.env("GIT_DIR", other.path().join(".git"))
        .env("GIT_WORK_TREE", other.path())
        .env("GIT_INDEX_FILE", other.path().join(".git/index"));
    assert!(output(&mut cmd).contains("\"next_id\":81"));
}

/// Stop a Git HTTPS negotiation when it exceeds the caller's deadline.
#[test]
fn private_decision_stops_waiting_for_a_silent_origin() {
    let fx = Fixture::new();
    let silent = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("https://{}/fixture.git", silent.local_addr().unwrap());
    g(fx.repo.path(), &["remote", "set-url", "origin", &url]);
    let started = Instant::now();
    let text = output(&mut fx.client("timeout", true));
    assert!(text.contains("timed out"), "{text}");
    assert!(started.elapsed() < Duration::from_secs(5));
    silent.set_nonblocking(true).unwrap();
    assert!(
        silent.accept().is_ok(),
        "Git did not reach the silent origin"
    );
}

/// The publisher's entry point fetches and verifies the protected data snapshot.
#[test]
fn private_decision_go_publisher_reads_protected_main() {
    let fx = Fixture::new();
    let mut cmd = fx.client("publish", true);
    output(&mut cmd);
    assert_eq!(
        g(fx.repo.path(), &["rev-parse", "refs/remotes/origin/main"]),
        fx.repo.base()
    );
}

/// Both stale and pending publication branches are read from the authenticated origin.
#[test]
fn private_decision_go_stale_and_pending_rows_use_the_origin() {
    let fx = Fixture::new();
    let mut cmd = fx.client("stale", true);
    cmd.env("PG_TEST_DECISION_ORIGIN", &fx.origin.url);
    output(&mut cmd);
}

/// Exercise the HOME-dependent Git configuration without opening a socket.
#[test]
fn private_decision_import_reads_origin_with_callers_home() {
    let home = tempfile::tempdir().unwrap();
    let origin = Fx::new();
    let repo = log_repo();
    let root = repo.path();
    g(
        origin.path(),
        &["update-ref", "refs/decision-ids/D-80", "HEAD"],
    );
    g(
        root,
        &["remote", "add", "origin", "fixture-transport::origin"],
    );
    fs::write(
        home.path().join(".gitconfig"),
        format!(
            "[url \"{}\"]\n insteadOf = fixture-transport::origin\n",
            origin.path().display()
        ),
    )
    .unwrap();
    assert!(output(&mut child(home.path(), root, "preview")).contains("\"next_id\":81"));
}

/// Run the public decision dispatcher under the parent fixture's environment.
#[test]
#[ignore = "invoked by private decision origin tests"]
fn private_decision_command_child() {
    let mode = std::env::var(CHILD).unwrap();
    let root = std::env::current_dir().unwrap();
    let home = PathBuf::from(std::env::var_os(HOME).unwrap());
    if mode == "publish" {
        check_snapshot_entry(&home, &root);
        return;
    }
    if mode == "stale" {
        let bare = home.join("fixture.git");
        let url = std::env::var("PG_TEST_DECISION_ORIGIN").unwrap();
        row_branches_updated_from_main(|repo| {
            g(
                repo,
                &["push", "-q", "--force", "--all", bare.to_str().unwrap()],
            );
            g(repo, &["remote", "add", "origin", &url]);
        });
        return;
    }
    if mode == "timeout" {
        let error =
            crate::decision_ledger::transfer::remote_floor(&root, Duration::from_millis(250))
                .unwrap_err();
        println!("{error}");
        return;
    }
    let mut args = [
        "import",
        "--data-repo",
        root.to_str().unwrap(),
        "--commit",
        "HEAD",
    ]
    .map(str::to_owned)
    .to_vec();
    if mode == "apply" {
        args.push("--apply".into());
        crate::decision_ledger::tests::with_replies(
            &home,
            &[
                ("POST /v1/decision_import", serde_json::json!({})),
                (
                    "POST /v1/decision_import",
                    serde_json::json!({"import_id":1}),
                ),
            ],
            |env| assert_eq!(crate::decision_ledger::run(env, &args), 0),
        );
    } else {
        assert_eq!(
            crate::decision_ledger::run(&BTreeMap::new(), &args),
            i32::from(mode == "wrong"),
        );
    }
}

/// Stop at the next stage of publication so the test needs no forge or review seats.
fn check_snapshot_entry(home: &Path, data: &Path) {
    let code = Fx::new();
    let evidence = crate::land::go_verify_tests::green();
    let manifest = Manifest {
        build: String::new(),
        policy: super::super::super::train::Policy {
            version: String::new(),
            git: String::new(),
            attributes: String::new(),
        },
        base: evidence.base.clone(),
        parts: vec![],
        review_rules: BTreeMap::new(),
        graph: vec![],
        left_out: vec![],
        merges: vec![],
        resolution: vec![],
        train_sha: evidence.head.clone(),
    };
    let error = run(
        home,
        code.path(),
        &manifest,
        &BTreeMap::from([("data-repo".into(), data.display().to_string())]),
        evidence.replay,
        None,
        &|| panic!("publication reached the review adapter"),
    );
    assert!(error.unwrap_err().contains("No such remote 'origin'"));
}
