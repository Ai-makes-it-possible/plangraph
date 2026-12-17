//! Synthetic interpreter for the native writer's unpinned review transport.

#[cfg(test)]
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

/// Install a managed interpreter that exercises Python argv and import-environment selection.
#[cfg(test)]
pub(super) fn install(root: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    static BINARY: OnceLock<Vec<u8>> = OnceLock::new();
    let bytes = BINARY.get_or_init(|| {
        let directory = tempfile::tempdir().unwrap();
        let binary = directory.path().join("review-transport");
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/native_writer_fixture/review_transport.rs");
        let output = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .arg(source)
            .arg("--edition=2021")
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        fs::read(binary).unwrap()
    });
    let venv = root.join("managed");
    let program = venv.join("bin/python");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::write(venv.join("pyvenv.cfg"), "").unwrap();
    fs::write(&program, bytes).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    program
}

#[cfg(test)]
mod runs {
    use super::super::{finished_resume, Fixture};
    use serde_json::Value;
    use std::{
        fs,
        os::unix::{fs::PermissionsExt, net::UnixStream},
        process::{Child, Command, Stdio},
        time::{Duration, Instant},
    };

    /// Exercise the default argv with no review-leg or transport override.
    fn command(fixture: &Fixture) -> Command {
        let mut command = fixture.command();
        command
            .env_remove("PLANGRAPH_NATIVE_REVIEW_CLI")
            .env("PYTHONSTARTUP", fixture.root.path().join("unmanaged"))
            .env("PYTHONHOME", fixture.root.path().join("unmanaged"));
        command
    }

    /// Set the response of the managed fixture transport for the next writer activation.
    fn mode(fixture: &Fixture, name: &str) {
        fs::write(fixture.root.path().join("managed/mode"), name).unwrap();
    }

    /// Launch the native writer and collect its private terminal record.
    fn fresh(fixture: &Fixture, command: Command) -> Value {
        let output = fixture.fresh(command, false);
        assert!(output.status.success(), "{output:?}");
        fixture.record()
    }

    /// Confirm that the native review outcome retained an exact unreviewed head.
    fn deferred(record: &Value, kind: &str, stage: &str) {
        let status = &record["review_status"];
        assert_eq!(status, "deferred_to_batch_seat", "{record:#}");
        assert_eq!(record["status"], "review_unseated");
        assert_eq!(record["exit_code"], 12);
        assert!(record["ended"].is_number());
        assert_eq!(record["review_deferred_head"], record["final_head"]);
        assert!(record["final_head"]
            .as_str()
            .is_some_and(|head| head.len() == 40));
        assert_eq!(record["review_cause"]["kind"], kind);
        assert_eq!(record["review_cause"]["stage"], stage);
        assert_eq!(record["review_rounds"], 0);
        assert!(record["review"].is_null());
        assert!(record["push_pending"].is_null());
        assert!(record["pushed"].is_null());
    }

    /// Preview refusals and a settled launch refusal retain their distinct causes.
    #[test]
    fn in_worker_routing_error_defers() {
        for (name, kind) in [
            ("route_failed", "routing_infrastructure"),
            ("policy", "policy"),
            ("quota", "quota"),
            ("launch_refused", "policy"),
        ] {
            let fixture = Fixture::prepare(env!("CARGO_BIN_EXE_pg-spawnd"));
            mode(&fixture, name);
            let record = fresh(&fixture, command(&fixture));
            let launched = name == "launch_refused";
            let stage = if launched {
                "seat_launch"
            } else {
                "route_preview"
            };
            deferred(&record, kind, stage);
            if name == "quota" {
                assert_eq!(record["review_cause"]["reset_at"], 1900000000);
            }
            let trace = fs::read_to_string(fixture.root.path().join("managed/trace")).unwrap();
            let previews = trace.lines().filter(|line| line.starts_with("route "));
            assert_eq!(previews.count(), 1);
            assert_eq!(trace.contains("spawn "), launched);
            fixture.expire_start_window();
            let ack = fixture.resume_with(command(&fixture), &fixture.request());
            assert_eq!(ack["ok"], true, "{ack:#}");
            let resumed = finished_resume(&fixture);
            deferred(&resumed, kind, stage);
            assert_ne!(resumed["final_head"], record["final_head"]);
        }
    }

    /// A completed seat still uses the same witness and verdict verification.
    #[test]
    fn weak_verdict_still_classifies() {
        let fixture = Fixture::prepare(env!("CARGO_BIN_EXE_pg-spawnd"));
        mode(&fixture, "weak");
        let record = fresh(&fixture, command(&fixture));
        assert_eq!(record["exit_code"], 4, "{record:#}");
        assert!(record["reason"]
            .as_str()
            .unwrap()
            .starts_with("weak_verdict"));
        assert!(record["review_status"].is_null());
        let trace = fs::read_to_string(fixture.root.path().join("managed/trace")).unwrap();
        assert_eq!(
            trace
                .lines()
                .filter(|line| line.starts_with("spawn "))
                .count(),
            3
        );

        let fixture = Fixture::prepare(env!("CARGO_BIN_EXE_pg-spawnd"));
        mode(&fixture, "accept");
        let record = fresh(&fixture, command(&fixture));
        assert_eq!(record["review"]["verdict"], "ACCEPT", "{record:#}");
        assert_eq!(record["review"]["head"], record["final_head"]);
        assert_eq!(record["review_rounds"], 1);
    }

    /// Live split dispatch can run out of a required family after a nonempty preview.
    #[test]
    fn split_missing_family_after_preview_defers() {
        let fixture = Fixture::prepare(env!("CARGO_BIN_EXE_pg-spawnd"));
        mode(&fixture, "split");
        let runtime = fixture.root.path().join("runtime");
        let socket_dir = runtime.join("plangraph");
        fs::create_dir_all(&socket_dir).unwrap();
        fs::set_permissions(&socket_dir, fs::Permissions::from_mode(0o700)).unwrap();
        let socket = socket_dir.join("spawnd.sock");
        fs::write(
            fixture
                .root
                .path()
                .join(".config/plangraph/reliability.json"),
            r#"{"review_parts":{"max_files":1}}"#,
        )
        .unwrap();
        let _supervisor = Supervisor::start(&fixture, &socket);
        let mut launch = command(&fixture);
        launch.env("XDG_RUNTIME_DIR", &runtime);
        let record = fresh(&fixture, launch);
        deferred(&record, "policy", "split_dispatch");
        assert_eq!(
            record["review_cause"]["reason"],
            "required_review_family_unavailable"
        );
        let trace = fs::read_to_string(fixture.root.path().join("managed/trace")).unwrap();
        assert_eq!(
            trace
                .lines()
                .filter(|line| line.starts_with("route "))
                .count(),
            2
        );
        assert!(!trace.contains("spawn "));
        assert_eq!(
            fs::read_dir(fixture.root.path().join("state/runs"))
                .unwrap()
                .count(),
            1
        );
    }

    struct Supervisor(Child);

    impl Supervisor {
        /// Start the real launcher on a socket private to the fixture.
        fn start(fixture: &Fixture, socket: &std::path::Path) -> Self {
            let mut command = fixture.command();
            let child = command
                .args(["serve", "--no-scope", "--socket"])
                .arg(socket)
                .arg("--state")
                .arg(fixture.root.path().join("state"))
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let supervisor = Self(child);
            let deadline = Instant::now() + Duration::from_secs(10);
            while UnixStream::connect(socket).is_err() {
                assert!(Instant::now() < deadline, "supervisor socket unavailable");
                std::thread::sleep(Duration::from_millis(25));
            }
            supervisor
        }
    }

    impl Drop for Supervisor {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// A resumed writer uses its saved pin or its owning host's legacy registry entry.
    #[test]
    fn resumed_review_uses_trusted_interpreter() {
        for legacy in [false, true] {
            let fixture = Fixture::prepare(env!("CARGO_BIN_EXE_pg-spawnd"));
            let program = fixture.root.path().join("managed/bin/python");
            let mut launch = command(&fixture);
            launch.env("PG_SPAWND_PYTHON", &program);
            let mut prior = fresh(&fixture, launch);
            assert_eq!(
                prior["review_python"]["program"],
                serde_json::json!(program)
            );
            let saved_pin = prior["review_python"].clone();
            if legacy {
                prior.as_object_mut().unwrap().remove("review_python");
                fs::write(fixture.directory.join("record.json"), prior.to_string()).unwrap();
            }
            fixture.expire_start_window();
            let resumed = fixture.resume_with(command(&fixture), &fixture.request());
            assert_eq!(resumed["ok"], true, "{resumed:#}");
            let record = finished_resume(&fixture);
            assert_eq!(record["review"]["verdict"], "ACCEPT", "{record:#}");
            assert_eq!(record["review_python"]["program"], saved_pin["program"]);
        }
        for broken in [false, true] {
            let fixture = Fixture::prepare(env!("CARGO_BIN_EXE_pg-spawnd"));
            if broken {
                mode(&fixture, "broken_imports");
            } else {
                fs::remove_file(fixture.root.path().join("managed/bin/python")).unwrap();
            }
            let record = fresh(&fixture, command(&fixture));
            assert!(record["reason"]
                .as_str()
                .unwrap()
                .starts_with("review_interpreter_unavailable"));
            assert!(record["ended"].is_number());
            assert!(record["session_id"].is_null());
            assert!(!fixture.directory.join("native.log").exists());
        }
    }
}

#[cfg(not(test))]
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};

/// Exercise the same helper and default spawner verbs as the managed Python entry.
#[cfg(not(test))]
fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let venv = Path::new(&argv[0]).parent().unwrap().parent().unwrap();
    assert_eq!(
        std::env::var("PG_SPAWND_PYTHON").as_deref(),
        Ok(argv[0].as_str())
    );
    assert!(std::env::var_os("PYTHONHOME").is_none());
    assert!(std::env::var_os("PYTHONSTARTUP").is_none());
    assert!(argv[1..].starts_with(&["-P".into(), "-s".into()]));
    let mode = fs::read_to_string(venv.join("mode")).unwrap_or_default();
    let mut trace = OpenOptions::new()
        .create(true)
        .append(true)
        .open(venv.join("trace"))
        .unwrap();
    if let Some(index) = argv.iter().position(|arg| arg == "-c") {
        writeln!(trace, "helper").unwrap();
        if mode == "broken_imports" {
            std::process::exit(2);
        }
        helper(&argv[index + 1]);
        return;
    }
    assert!(argv
        .windows(2)
        .any(|args| args == ["-m", "plangraph.spawner.cli"]));
    if argv.iter().any(|arg| arg == "--help") {
        writeln!(trace, "probe").unwrap();
        return;
    }
    let card_index = argv.iter().position(|arg| arg == "--card").unwrap();
    let card = &argv[card_index + 1];
    let head = card
        .split_once("\"head\":\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    let operation = &argv[card_index - 1];
    writeln!(trace, "{operation} {head}").unwrap();
    if operation == "route" {
        match mode.as_str() {
            "route_failed" => {
                eprintln!("routing-policy refused under quota");
                std::process::exit(2);
            }
            "policy" => println!(
                r#"{{"status":"review_route_refusal","cause":{{"kind":"policy","stage":"route_preview","reason":"review_route_denied"}}}}"#
            ),
            "quota" => println!(
                r#"{{"legs":[],"skipped":[{{"leg":"fixture","reason":"limited","evidence":{{"status":429,"reset_at":1900000000}}}}]}}"#
            ),
            "split" => {
                let leg = r#"{"id":"opencode-go-muse-ember","harness":"opencode","model":"muse","family":"muse","tool_mode":"tools"}"#;
                println!(r#"{{"first_leg":{leg},"legs":[{leg}],"skipped":[]}}"#);
            }
            _ => println!(r#"{{"legs":[{{"id":"claude-sonnet-5-5-high"}}]}}"#),
        }
        return;
    }
    assert_eq!(operation, "spawn");
    if mode == "launch_refused" {
        println!(
            r#"{{"status":"review_route_refusal","run_id":"run-fallback","seat":{{"status":"refused","survivors":[]}},"cause":{{"kind":"policy","stage":"seat_launch","reason":"review_route_denied"}}}}"#
        );
        return;
    }
    let (evidence, outcome) = if mode == "weak" {
        (
            "",
            r#""status":"failed","role":"review","review_status":"no_verdict","exit_code":6,"started":1,"ended":2,"reason":"no_verdict: files_read_missing""#,
        )
    } else {
        ("FILES READ: writer.txt\\n", r#""status":"completed""#)
    };
    println!(
        r#"{{"run_id":"run-review",{outcome},"head_sha":"{head}","host":"fixture-review","overflow_remote":true,"item_key":"demo:FIXTURE","stdout_tail":"{evidence}TESTS: cargo test -p fixture — 1 passed\nHEAD: {head}\nVERDICT: ACCEPT\n","chosen_leg":{{"id":"claude-sonnet-5-5-high","harness":"claude","tool_mode":"tools"}}}}"#
    );
}

/// Answer only the helpers exercised by the writer with fixture families and brief text.
#[cfg(not(test))]
fn helper(code: &str) {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).unwrap();
    let mapping = || {
        input
            .trim()
            .trim_matches(['[', ']'])
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(|name| {
                let family = if name.contains("claude") || name.contains("anthropic") {
                    "anthropic"
                } else {
                    "openai"
                };
                format!("{name}:\"{family}\"")
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    if code.contains("model_family") {
        println!("{{{}}}", mapping());
    } else if code.contains("seat_family") {
        println!(
            r#"{{"canonical":{{{}}},"registered":["openai","anthropic"]}}"#,
            mapping()
        );
    } else if code.contains("render_brief") {
        println!("Fixture review brief");
    } else {
        assert!(code.contains("native_codex_preflight"));
    }
}
