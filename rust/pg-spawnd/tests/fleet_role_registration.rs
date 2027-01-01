//! Run the documented Bash launcher adapter against the real local publisher.
#![cfg(target_os = "linux")]

use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_pg-spawnd");
const KEY: &str = "fixture/private-stable-role";

const LAUNCH: &str = r#"
exec 9>"$2"
if [[ $3 != unlocked ]]; then flock -n 9 || exit 40; fi
pg_role_start "$1" "$4" "$2" "$5" "$6" "$7" || exit 41
trap pg_role_close EXIT
printf '%s\n' ready
while IFS= read -r -t 30 action; do
    case "$action" in
        turn|event_wait|unknown) pg_role_send "$action" || exit 42 ;;
        close) pg_role_close; wait "$pg_role_child" || exit 43 ;;
        idle) pg_role_without_fds /bin/sleep 7 || exit 46 ;;
        crash) kill -KILL "$pg_role_child"; wait "$pg_role_child" 2>/dev/null || : ;;
        unlock) exec 9>&-; wait "$pg_role_child" && exit 44 ;;
        *) exit 45 ;;
    esac
    printf '%s\n' "$action"
done
"#;

struct Launcher {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Launcher {
    /// Start a real Bash holder with the adapter from the checked-in spec.
    fn spawn(root: &Path, lock: &str, mode: &str, provider: &str, label: &str, key: &str) -> Self {
        let spec = include_str!("../../../docs/specs/WEB-NOW-EVERY-AGENT-KIND.md");
        let adapter = spec
            .split_once("<!-- fleet-role-launcher-begin -->\n```bash\n")
            .unwrap()
            .1
            .split_once("\n```")
            .unwrap()
            .0;
        let mut child = Command::new("/bin/bash")
            .args(["-c", &format!("{adapter}\n{LAUNCH}"), "fixture", BIN])
            .arg(root.join(lock))
            .arg(mode)
            .arg(root.join("state"))
            .args([provider, label, key])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("PG_SPAWND_INSTALLED_LAUNCHER", "1")
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
        }
    }

    /// Read the fixture acknowledgment, which follows the producer's atomic write.
    fn response(&mut self) -> String {
        let mut response = String::new();
        self.output.read_line(&mut response).unwrap();
        response.trim_end().to_owned()
    }

    /// Drive one transition without waiting for a timer or scanning for a file.
    fn step(&mut self, action: &str) {
        writeln!(self.input, "{action}").unwrap();
        assert_eq!(self.response(), action);
    }
}

impl Drop for Launcher {
    /// Reap the fixture even when an assertion fails.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Collect or publish through the actual CLI with a synthetic home and process scan.
fn inventory(root: &Path, flags: &[&str]) -> Value {
    let output = Command::new(BIN)
        .arg("agents-view")
        .args(flags)
        .env_clear()
        .env("HOME", root)
        .env("HOSTNAME", "fixture-computer")
        .env("PLANGRAPH_SPAWN_STATE", root.join("state"))
        .env("PLANGRAPH_SCRUB_WORDS", root.join("words"))
        .env("PLANGRAPH_AGENTS_PROC", root.join("processes"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("fixture/private"));
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Isolate all file inputs, mask one curated label, and retain an ordinary session.
fn fixture() -> tempfile::TempDir {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    fs::create_dir(root.join("processes")).unwrap();
    fs::create_dir_all(root.join("state/sessions")).unwrap();
    fs::write(root.join("words"), "MaskedCoordinator\n").unwrap();
    fs::write(
        root.join("state/sessions/ordinary.json"),
        r#"{"name":"Ordinary","seq":1,"ts":1,"session_id":"fixture-session","run_id":"fixture-run","state":"running"}"#,
    )
    .unwrap();
    fixture
}

/// Get the published row for the named coordinator, independently of row ordering.
fn coordinator<'a>(view: &'a Value, program: &str) -> &'a Value {
    view["hosts"][0]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["role"] == "coordinator" && row["runtime"] == program)
        .unwrap()
}

/// Check that exactly one generation occupies the producer's private record path.
fn registration_path(root: &Path) -> PathBuf {
    let paths: Vec<_> = fs::read_dir(root.join("state/sessions"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "json")
                && path.file_stem().unwrap() != "ordinary"
        })
        .collect();
    assert_eq!(paths.len(), 1);
    assert_eq!(fs::metadata(&paths[0]).unwrap().mode() & 0o077, 0);
    paths.into_iter().next().unwrap()
}

/// Read the record for the single-role fixture through its real registry.
fn registration(root: &Path) -> Value {
    serde_json::from_slice(&fs::read(registration_path(root)).unwrap()).unwrap()
}

/// Separate launchers can report simultaneous providers and a turn boundary.
#[test]
fn launcher_roles_reach_masked_publication_across_a_turn_boundary() {
    let fixture = fixture();
    let root = fixture.path();
    let mut first = Launcher::spawn(root, "first.lock", "locked", "codex", "Fixture lead", KEY);
    let mut second = Launcher::spawn(
        root,
        "second.lock",
        "locked",
        "claude",
        "MaskedCoordinator",
        "fixture/private-second",
    );
    assert_eq!(first.response(), "ready");
    assert_eq!(second.response(), "ready");
    first.step("turn");
    second.step("event_wait");
    let compare_roster = || {
        let live = inventory(root, &["--local", "--write", "--json"]);
        let published = inventory(root, &["--publish"]);
        for view in [&live, &published] {
            assert_eq!(view["hosts"][0]["agents"].as_array().unwrap().len(), 3);
            assert!(!view.to_string().contains("MaskedCoordinator"));
        }
        for provider in ["codex", "claude"] {
            let source = coordinator(&live, provider);
            let visible = coordinator(&published, provider);
            for field in ["id", "state", "wait"] {
                assert_eq!(source[field], visible[field], "{provider} {field}");
            }
        }
        published
    };
    let turn = compare_roster();
    assert_eq!(coordinator(&turn, "codex")["state"], "running");
    assert_eq!(coordinator(&turn, "claude")["state"], "waiting");
    first.step("event_wait");
    second.step("turn");
    let waiting = compare_roster();
    let other = coordinator(&waiting, "claude");
    assert_eq!(other["id"], coordinator(&turn, "claude")["id"]);
    assert_eq!(other["state"], "running");
    assert!(other["wait"].is_null());
    let row = coordinator(&waiting, "codex");
    assert_eq!(row["id"], coordinator(&turn, "codex")["id"]);
    assert_eq!(row["state"], "waiting");
    assert_eq!(row["wait"], "next_event");
    first.step("unknown");
    let unknown = inventory(root, &["--local", "--json"]);
    assert_eq!(coordinator(&unknown, "codex")["state"], "unknown");
    assert!(coordinator(&unknown, "codex")["wait"].is_null());
    first.step("close");
    let closed = inventory(root, &["--local", "--json"]);
    assert_eq!(closed["hosts"][0]["agents"].as_array().unwrap().len(), 2);
}

/// An unlocked launcher and competing role key cannot publish; takeover advances sequence.
#[test]
fn producer_refuses_missing_authority_and_preserves_generation_on_takeover() {
    let fixture = fixture();
    let root = fixture.path();
    let mut unlocked = Launcher::spawn(root, "first.lock", "unlocked", "codex", "Fixture", KEY);
    assert_eq!(unlocked.response(), "");
    assert_eq!(unlocked.child.wait().unwrap().code(), Some(41));

    let mut first = Launcher::spawn(root, "first.lock", "locked", "codex", "Fixture", KEY);
    assert_eq!(first.response(), "ready");
    first.step("turn");
    let original = registration(root);
    assert_eq!(original["fleet_role"]["holder"]["pid"], first.child.id());
    assert_eq!(original["name"], KEY);
    let mut conflict = Launcher::spawn(root, "other.lock", "locked", "codex", "Conflict", KEY);
    assert_eq!(conflict.response(), "");
    assert_eq!(conflict.child.wait().unwrap().code(), Some(41));
    assert_eq!(registration(root)["seq"], original["seq"]);
    first.step("idle");
    let renewed = registration(root);
    assert_eq!(renewed["seq"], original["seq"]);
    assert_eq!(renewed["fleet_role"]["activity"], "turn");
    assert!(
        renewed["fleet_role"]["lease_expires_ts"].as_u64().unwrap()
            > original["fleet_role"]["lease_expires_ts"].as_u64().unwrap()
    );
    first.step("crash");
    drop(first);
    let dead = inventory(root, &["--local", "--json"]);
    assert_eq!(dead["hosts"][0]["agents"].as_array().unwrap().len(), 1);

    let mut next = Launcher::spawn(root, "first.lock", "locked", "codex", "Fixture", KEY);
    assert_eq!(next.response(), "ready");
    let replacement = registration(root);
    assert_eq!(replacement["seq"], original["seq"].as_u64().unwrap() + 1);
    assert_eq!(replacement["fleet_role"]["holder"]["pid"], next.child.id());
    next.step("unlock");
    let ended = inventory(root, &["--local", "--json"]);
    assert_eq!(ended["hosts"][0]["agents"].as_array().unwrap().len(), 1);
}

/// A damaged producer record is refused and reported without hiding ordinary sessions.
#[test]
fn unreadable_previous_generation_does_not_admit_a_new_role() {
    let fixture = fixture();
    let root = fixture.path();
    let mut first = Launcher::spawn(root, "first.lock", "locked", "codex", "Fixture", KEY);
    assert_eq!(first.response(), "ready");
    first.step("close");
    drop(first);
    let path = registration_path(root);
    fs::write(&path, "{").unwrap();

    let mut next = Launcher::spawn(root, "first.lock", "locked", "codex", "Fixture", KEY);
    assert_eq!(next.response(), "");
    assert_eq!(next.child.wait().unwrap().code(), Some(41));
    assert_eq!(fs::read_to_string(&path).unwrap(), "{");
    let view = inventory(root, &["--local", "--json"]);
    let host = &view["hosts"][0];
    assert_eq!(host["agents"].as_array().unwrap().len(), 1);
    assert_eq!(host["agents"][0]["name"], "Ordinary");
    assert!(host["failed_sources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|failure| failure["source"] == "sessions"));
}
