//! Command interfaces for the remaining preflight callers.
use pg_worker_core::stall::{self, Opts};
use serde_json::{json, Value};
use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use super::{admit, Environment, Request, Step};

#[path = "preflight_cargo_argv.rs"]
mod argv;

/// Cargo has one deadline owner. The existing caller still bounds ordinary commands.
pub(crate) fn caller_timeout(input: Value) -> Result<Value, String> {
    let (command, seconds): (Vec<String>, f64) =
        serde_json::from_value(input).map_err(|error| error.to_string())?;
    Ok(if matches!(argv::compiler(&command), Ok(Some(_))) {
        Value::Null
    } else {
        json!(seconds)
    })
}

/// Run Cargo through target admission and preserve the ordinary check compatibility path.
pub(crate) fn process(command: &[String]) -> i32 {
    let started = Instant::now();
    let result = serde_json::from_reader::<_, (PathBuf, Environment, f64, u32)>(io::stdin().lock());
    let (mut cwd, mut env, seconds, owner) = match result {
        Ok(input) => input,
        Err(error) => {
            eprintln!("preflight-process: {error}");
            return 1;
        }
    };
    let Ok(timeout) = Duration::try_from_secs_f64(seconds) else {
        eprintln!("preflight-process: invalid timeout");
        return 1;
    };
    let Some(deadline) = started.checked_add(timeout) else {
        eprintln!("preflight-process: invalid deadline");
        return 1;
    };
    if command.is_empty() {
        eprintln!("preflight-process requires a command");
        return 1;
    }
    let compiler = match argv::compiler(command) {
        Ok(compiler) => compiler,
        Err(refusal) => {
            eprintln!("{refusal}");
            return 1;
        }
    };
    let compiling = compiler.is_some();
    let (inner, launcher_env) = if let Some(compiler) = compiler {
        let launcher_env = (!compiler.prefix.is_empty()).then(|| env.clone());
        for change in compiler.prefix {
            if let Err(error) = change.apply(&mut env, &mut cwd) {
                eprintln!("preflight-process: env wrapper cannot change directory: {error}");
                return 1;
            }
        }
        (compiler.cargo, launcher_env)
    } else {
        (command, None)
    };
    let request = Request {
        command: inner.to_vec(),
        cwd,
        env,
        stage: None,
        owner,
        deadline,
    };
    if compiling {
        let (_, code, output, _) = admit(request, Step::Rust, launcher_env.as_ref());
        print!("{output}");
        return process_code(code);
    }
    match forward(request.process(), request.deadline) {
        Ok(code) => code,
        Err(error) => {
            println!("check: FAIL: {}: {error}", command[0]);
            1
        }
    }
}

/// Preserve the legacy combined command stream and its timeout owner.
#[cfg(unix)]
fn forward(mut command: Command, _deadline: Instant) -> io::Result<i32> {
    use std::os::{
        fd::{FromRawFd, OwnedFd},
        unix::process::CommandExt,
    };
    // SAFETY: dup returns a new descriptor for this process's captured stdout.
    let fd = unsafe { libc::dup(libc::STDOUT_FILENO) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is uniquely owned and transferred to Command.
    command.stderr(unsafe { OwnedFd::from_raw_fd(fd) });
    Err(command.exec())
}

/// The worker supervisor's kill-on-close job owns the entire Windows check tree.
#[cfg(windows)]
fn forward(mut command: Command, deadline: Instant) -> io::Result<i32> {
    use std::os::windows::io::{AsHandle, OwnedHandle};
    let stdout: OwnedHandle = io::stdout().as_handle().try_clone_to_owned()?;
    command.stderr(stdout);
    // The compatibility caller has the ordinary-check deadline and reads partial output.
    let status = stall::status_until_with(
        &mut command,
        deadline
            .checked_add(Duration::from_secs(1))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid deadline"))?,
        Instant::now,
        std::thread::sleep,
    )?;
    Ok(status.code().unwrap_or(1))
}

fn process_code(code: i32) -> i32 {
    if code < 0 {
        128 - code
    } else {
        code
    }
}

/// Take the staging path supplied by the caller's existing cleanup scope.
fn build_input(input: Value, step: Step) -> Result<Request, String> {
    let (root, env, stage, owner): (PathBuf, Environment, PathBuf, u32) =
        serde_json::from_value(input).map_err(|error| error.to_string())?;
    Ok(build_request(root, env, stage, owner, step))
}

/// Both compiler consumers use the same command, target admission and staging.
fn build_request(
    root: PathBuf,
    env: Environment,
    stage: PathBuf,
    owner: u32,
    step: Step,
) -> Request {
    Request {
        command: build_command(step),
        cwd: root,
        env,
        stage: Some(stage),
        owner,
        deadline: Instant::now() + Duration::from_secs(600),
    }
}

fn build_command(step: Step) -> Vec<String> {
    let package = match step {
        Step::PolicyBuild => ["--quiet", "-p", "pg-policy"].as_slice(),
        _ => ["-p", "plangraph-cli", "--bin", "plangraph"].as_slice(),
    };
    [
        "cargo",
        "build",
        "--locked",
        "--manifest-path",
        "rust/Cargo.toml",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain(
        package
            .iter()
            .copied()
            .chain(["--message-format=json"])
            .map(str::to_owned),
    )
    .collect()
}

/// A standalone Cargo package need not build the workspace policy crate.
pub(crate) fn policy_command(root: &Path) -> Value {
    let manifest = root.join("rust/Cargo.toml");
    if !manifest.is_file() {
        return Value::Null;
    }
    let standalone_only = std::fs::read_to_string(manifest)
        .ok()
        .and_then(|text| toml::from_str::<toml::Table>(&text).ok())
        .is_some_and(|table| {
            let workspace = table.get("workspace");
            let exclusion_only = workspace.is_some_and(|workspace| {
                workspace
                    .get("exclude")
                    .and_then(toml::Value::as_array)
                    .is_some_and(|exclude| !exclude.is_empty())
                    && workspace
                        .get("members")
                        .and_then(toml::Value::as_array)
                        .is_none_or(Vec::is_empty)
                    && !table.contains_key("package")
            });
            exclusion_only
                || (workspace.is_none()
                    && table
                        .get("package")
                        .and_then(|package| package.get("name"))
                        .and_then(toml::Value::as_str)
                        .is_some_and(|name| name != "pg-policy"))
        });
    if standalone_only {
        Value::Null
    } else {
        json!(build_command(Step::PolicyBuild))
    }
}

/// Return one complete policy result. Cargo output cannot supply an unstaged executable.
pub(crate) fn policy(input: Value) -> Result<Value, String> {
    let request = build_input(input, Step::PolicyBuild)?;
    let (_, code, text, binary) = admit(request, Step::PolicyBuild, None);
    Ok(json!([process_code(code), text, binary]))
}

/// Stage the CLI before the affected-test deadline starts.
pub(crate) fn train(input: Value) -> Result<Value, String> {
    let request = build_input(input, Step::TrainCliBuild)?;
    let (_, _, text, binary) = admit(request, Step::TrainCliBuild, None);
    eprint!("{text}");
    binary
        .map(|binary| json!(binary))
        .ok_or_else(|| "plangraph-cli build did not produce PLANGRAPH_TEST_CLI".into())
}

/// A standalone class-search gate uses the same admission and owns its staged copy.
pub(crate) fn policy_check(args: &[String]) -> i32 {
    let [root, base, owner, extra @ ..] = args else {
        eprintln!("preflight-policy-check requires a root, base and caller pid");
        return 1;
    };
    let Ok(owner) = owner.parse() else {
        eprintln!("preflight-policy-check requires a caller pid");
        return 1;
    };
    let result = run_policy_check(Path::new(root), base, owner, extra);
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("pg-policy: {error}");
            1
        }
    }
}

/// Build a staged policy executable and run the checks selected by the caller.
fn run_policy_check(root: &Path, base: &str, owner: u32, extra: &[String]) -> io::Result<i32> {
    let stage = tempfile::tempdir()?;
    let request = build_request(
        root.to_owned(),
        std::env::vars_os()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .collect(),
        stage.path().join("artifact"),
        owner,
        Step::PolicyBuild,
    );
    let (_, code, text, binary) = admit(request, Step::PolicyBuild, None);
    print!("{text}");
    let Some(binary) = binary else {
        return Ok(process_code(code));
    };
    let stages = if extra.is_empty()
        && root
            .join("rust/plangraph-cli/src/ci_select/mod.rs")
            .is_file()
    {
        vec![vec![
            OsStr::new("--fast-check"),
            OsStr::new("--base"),
            OsStr::new(base),
        ]]
    } else {
        vec![
            vec![OsStr::new("--test-sources"), root.as_os_str()],
            extra.iter().map(OsStr::new).collect(),
            vec![
                OsStr::new("--class-search"),
                OsStr::new("--range"),
                OsStr::new(base),
            ],
        ]
    };
    let parent = super::platform::Owner::watch(owner)?;
    for args in stages {
        let mut command = Command::new(&binary);
        command.args(args).current_dir(root);
        let result = stall::supervise_with_cancel(
            command,
            &Opts {
                timeout: Some(Duration::from_secs(60)),
                ..Opts::default()
            },
            &|| parent.cancelled(),
        )?;
        print!("{}", String::from_utf8_lossy(&result.output));
        let code = result.code.unwrap_or(1);
        if code != 0 || result.timed_out || result.cancelled {
            return Ok(if code == 0 { 1 } else { code });
        }
    }
    Ok(0)
}
