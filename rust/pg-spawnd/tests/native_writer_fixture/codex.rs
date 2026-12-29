//! Model-free Codex process shared by the native writer and resume integration tests.
#[path = "codex_failures.rs"]
mod failures;
use failures::{interrupted_turn, quota_stop};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{Read, Write},
    os::fd::FromRawFd,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{self, Command, Stdio},
    thread,
    time::Duration,
};

const FOLLOW_UP: &str = "\n\n# Follow-up\n\n";

/// Match the exact filesystem denial independently of the selected profile name.
fn denies(args: &[&str], path: &Path) -> bool {
    let rule = format!("{}=\"none\"", serde_json::to_string(path).unwrap());
    args.windows(2).any(|pair| {
        pair[0] == "-c"
            && pair[1]
                .strip_prefix("permissions.writer.filesystem={")
                .is_some_and(|table| table.split([',', '}']).any(|entry| entry == rule))
    })
}

/// Use the same configured location for native-tools, fresh and resumed fixture launches.
fn fixture_rules_apply(args: &[&str]) -> bool {
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| PathBuf::from(env::var_os("HOME").unwrap()).join(".config"));
    args.contains(&"default_permissions=\"writer\"")
        && denies(args, &config.join("plangraph/keeper.json"))
        && !args
            .iter()
            .any(|arg| arg.starts_with("sandbox_mode=") || *arg == "--sandbox")
}

/// Launch the fixture child with the real CLI arguments and a separate protocol stream.
pub(super) fn script(shebang: &str) -> String {
    let executable = env::current_exe().unwrap();
    let executable = shlex::try_quote(executable.to_str().unwrap()).unwrap();
    format!(
        "#!{shebang}\nexec 3>&1 4< <(printf '%s\\0' \"$@\")\n\
         PG_TEST_CODEX_CHILD=1 exec {executable} --exact codex_fixture::codex_child --nocapture >/dev/null\n"
    )
}

/// Run the fixture process with stdin reserved for the prompt and fd 3 for Codex output.
#[test]
fn codex_child() {
    if env::var_os("PG_TEST_CODEX_CHILD").is_none() {
        return;
    }
    // The launcher gives this process exclusive ownership of both descriptors.
    let (mut output, mut arguments) =
        unsafe { (fs::File::from_raw_fd(3), fs::File::from_raw_fd(4)) };
    let mut args = String::new();
    arguments.read_to_string(&mut args).unwrap();
    drop(arguments);
    let args: Vec<_> = args.strip_suffix('\0').unwrap().split('\0').collect();
    match args[0] {
        "--version" => {
            writeln!(output, "codex-cli 0.169.0").unwrap();
            return;
        }
        "sandbox" => {
            let child = args.iter().position(|arg| *arg == "--").unwrap() + 1;
            if let [_, "--child-start", control, denied] = &args[child..] {
                if fixture_rules_apply(&args[..child]) && denies(&args[..child], Path::new(denied))
                {
                    assert_eq!(fs::read(control).unwrap(), b"public stand-in\n");
                    output
                        .write_all(pg_worker_core::host_readiness::READ_BAN_OK)
                        .unwrap();
                    return;
                }
            }
            let status = Command::new(args[child])
                .args(&args[child + 1..])
                .stdout(Stdio::from(output))
                .status()
                .unwrap();
            process::exit(status.code().unwrap_or(1));
        }
        _ => {}
    }
    assert!(
        fixture_rules_apply(&args),
        "native writer profile omitted a required denial"
    );
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    if input.contains("sandbox error marker") {
        session(&mut output, "sandbox-error-session");
        emit(
            &mut output,
            json!({"type":"item.completed","item":{
                "type":"command_execution","exit_code":1,
                "aggregated_output":"bwrap: setting up uid map: Permission denied"
            }}),
        );
        completed(&mut output, 10, 10);
        return;
    }
    let cwd = env::current_dir().unwrap();
    let run = cwd.parent().unwrap();
    let briefing;
    let (original, prompt) = if args.contains(&"resume") {
        let brief: PathBuf = serde_json::from_str(
            input
                .trim()
                .strip_prefix("Read follow-up brief at ")
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            brief.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(brief.parent(), Some(run));
        briefing = fs::read_to_string(brief).unwrap();
        let (original, prompt) = briefing.split_once(FOLLOW_UP).unwrap();
        let expected = if prompt.contains("external fix") {
            "brief marker"
        } else if original.contains("client marker") {
            "brief marker client marker"
        } else {
            "brief marker reject marker\nWhy: fixture item\n# Run values\nNAME: fixture-batch\n"
        };
        assert_eq!(original, expected);
        (original, prompt)
    } else {
        (input.as_str(), input.as_str())
    };
    let typed = original.contains("### demo:FIXTURE");
    let record = read_json(&run.join("record.json"));
    if ["kill marker", "fail marker", "missing marker"]
        .iter()
        .any(|marker| prompt.contains(marker))
    {
        interrupted_turn(prompt, &mut output);
    }
    assert!(
        ["brief marker", "requests changes", "external fix"]
            .iter()
            .any(|marker| prompt.contains(marker)),
        "{prompt}"
    );
    assert_eq!(arg_after(&args, "-m"), "gpt-6.2-sol");
    if prompt.contains("hold marker") {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        fs::write("hold.pid", format!("{} {}", process::id(), child.id())).unwrap();
        thread::sleep(Duration::from_secs(30));
        child.wait().unwrap();
        return;
    }
    if args.contains(&"resume") {
        resume_turn(&args, original, prompt, &cwd, &record);
        let mut fix = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("fix.txt")
            .unwrap();
        writeln!(fix, "fixed after review").unwrap();
        commit("fix", &["fix.txt"]);
    } else {
        write_turn(prompt, run, &record);
        session(&mut output, "fixture-session");
        if prompt.contains("quota marker") {
            quota_stop(&mut output);
        }
    }
    if typed {
        let command = read_json(
            &cwd.ancestors()
                .nth(4)
                .unwrap()
                .join("write-status-command.json"),
        );
        let mut command = from_json_command(&command);
        command.env("PG_TEST_FIXTURE_WRITE_STATUS", "1");
        let mode = if prompt.contains("deferred slices stale head") {
            "stale"
        } else {
            "current"
        };
        run_with_input(&mut command, mode.as_bytes());
    }
    completed(&mut output, 1000, 234);
    writeln!(output, "tokens used\n1,234").unwrap();
}

/// Look up the value after a required CLI flag.
fn arg_after<'a>(args: &[&'a str], flag: &str) -> &'a str {
    args[args.iter().position(|arg| *arg == flag).unwrap() + 1]
}

/// Decode fixture JSON from disk.
fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

/// Create a child command from the fixture's JSON argument vector.
fn from_json_command(args: &Value) -> Command {
    let mut args = args
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap());
    let mut command = Command::new(args.next().unwrap());
    command.args(args);
    command
}

/// Run a fixture helper with controlled input and return its successful output.
fn run_with_input(command: &mut Command, input: &[u8]) -> Vec<u8> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{command:?}: {output:?}");
    output.stdout
}

/// Send one event over the fixture's Codex protocol stream.
fn emit(output: &mut fs::File, event: Value) {
    writeln!(output, "{event}").unwrap();
}

/// Report the session identifier as Codex does before completing a turn.
fn session(output: &mut fs::File, id: &str) {
    emit(output, json!({"type":"thread.started","thread_id":id}));
}

/// Report token usage at the end of a turn.
fn completed(output: &mut fs::File, input: u64, output_tokens: u64) {
    emit(
        output,
        json!({"type":"turn.completed","usage":{
            "input_tokens":input,"output_tokens":output_tokens
        }}),
    );
}

/// Execute real Git under the test worktree's assigned commit hooks.
fn git(args: &[&str]) -> String {
    let output = Command::new("git").args(args).output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Save a fixture change using the roster the host shares with the head gate.
fn commit(message: &str, paths: &[&str]) {
    let items: Vec<String> =
        serde_json::from_str(&env::var("PG_WRITER_PLAN_ITEMS").unwrap()).unwrap();
    let mut add = vec!["add"];
    add.extend(paths);
    git(&add);
    let mut args = vec![
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-m",
        message,
    ];
    let trailer = items.first().map(|item| format!("Plan-Item: {item}"));
    if let Some(trailer) = trailer.as_deref() {
        args.extend(["-m", trailer]);
    }
    git(&args);
}

/// Check the saved session boundary, sandbox arguments and admission capacity on resume.
fn resume_turn(args: &[&str], original: &str, prompt: &str, cwd: &Path, record: &Value) {
    assert_eq!(arg_after(args, "resume"), "fixture-session");
    let launch = &args[..args.iter().position(|arg| *arg == "resume").unwrap()];
    let git_dir = git(&["rev-parse", "--absolute-git-dir"]);
    assert_eq!(
        Path::new(arg_after(launch, "--cd")).canonicalize().unwrap(),
        cwd
    );
    assert_eq!(arg_after(launch, "--add-dir"), git_dir);
    let common_dir = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]);
    assert_ne!(common_dir, git_dir);
    let roots = args
        .iter()
        .find(|arg| arg.starts_with("permissions.writer.filesystem="))
        .unwrap();
    for root in [&git_dir, &common_dir] {
        assert!(roots.contains(&format!("{root:?}=\"write\"")));
    }
    if prompt.contains("SSH fixture") {
        let home = PathBuf::from(env::var_os("HOME").unwrap());
        assert!(denies(args, &home.join(".ssh")));
        assert!(denies(args, &home.join("fixture-agent.sock")));
        assert!(env::var_os("SSH_AUTH_SOCK").is_none());
        git(&[
            "fetch",
            "ssh://fixture.invalid/repo.git",
            "main:refs/remotes/fixture/main",
        ]);
        let rejected = Command::new("git")
            .args([
                "fetch",
                "ssh://untrusted.invalid/repo.git",
                "main:refs/remotes/untrusted/main",
            ])
            .output()
            .unwrap();
        assert!(
            !rejected.status.success(),
            "untrusted host reached upload-pack"
        );
    }
    if prompt.contains("external fix") {
        assert_eq!(
            env::var("PATH").unwrap(),
            record["tool_path"].as_str().unwrap()
        );
        assert!(args.contains(&"default_permissions=\"writer\""));
    } else {
        assert!(
            prompt.contains("requests changes") && prompt.contains("HIGH writer.txt:1"),
            "{prompt}"
        );
        let rejected = original.contains("reject marker");
        assert_eq!(
            prompt.contains("drop the fixture scope"),
            rejected && !Path::new("fix.txt").exists(),
            "{prompt}"
        );
        if rejected {
            let rows: Vec<_> = fs::read_dir(cwd.ancestors().nth(2).unwrap())
                .unwrap()
                .map(|entry| entry.unwrap().path().join("record.json"))
                .filter(|path| path.is_file())
                .map(|path| read_json(&path))
                .collect();
            let input =
                json!({"profile":{},"places":record["writer_places"],"card":record,"runs":rows});
            let reply = run_with_input(
                Command::new("pg-spawnd").args(["native-writer-policy", "capacity"]),
                input.to_string().as_bytes(),
            );
            assert_eq!(record["status"], "running");
            assert_eq!(
                serde_json::from_slice::<Value>(&reply).unwrap(),
                json!([1, 1])
            );
        }
    }
}

/// Save the initial fixture change, with optional steering and deferred slices.
fn write_turn(prompt: &str, run: &Path, record: &Value) {
    if prompt.contains("reject marker") {
        let reply = run_with_input(
            Command::new("pg-spawnd")
                .arg("steer-local")
                .arg(run.file_name().unwrap())
                .arg("--state")
                .arg(run.ancestors().nth(2).unwrap()),
            b"drop the fixture scope",
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).unwrap()["steered"],
            true,
            "{reply:?}"
        );
    }
    fs::write("writer-path", env::var("PATH").unwrap()).unwrap();
    let marker = ["reject marker", "client marker", "late marker"]
        .into_iter()
        .find(|marker| prompt.contains(marker))
        .unwrap_or("");
    fs::write("writer.txt", format!("written on selected host\n{marker}")).unwrap();
    commit("writer", &["writer.txt", "writer-path"]);
    if prompt.contains("deferred slices fixture") {
        let status = Path::new(record["writer_status_path"].as_str().unwrap());
        fs::create_dir_all(status.parent().unwrap()).unwrap();
        let skill = prompt
            .split_once("## Fixture skill source\n")
            .unwrap()
            .1
            .split_once("\n## End fixture skill source")
            .unwrap()
            .0;
        let mut payload: Value = serde_json::from_str(
            skill
                .split_once("```json\n")
                .unwrap()
                .1
                .split_once("\n```")
                .unwrap()
                .0,
        )
        .unwrap();
        let mut second = payload["items"][0].clone();
        second["id"] = json!("SECOND-SLICE");
        payload["items"].as_array_mut().unwrap().push(second);
        fs::write(status.with_extension("slices.json"), payload.to_string()).unwrap();
    }
}
