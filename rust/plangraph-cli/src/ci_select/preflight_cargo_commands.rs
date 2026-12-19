//! Compatibility command interfaces for the remaining preflight callers.
use serde_json::{json, Value};
use std::{io, path::PathBuf, process::Command};

use super::{admit, Environment, Request, Step, BINDING};

/// Run Cargo inside the current preflight admission, or forward an ordinary check.
pub(crate) fn process(command: &[String]) -> i32 {
    let result = serde_json::from_reader::<_, (PathBuf, Environment)>(io::stdin().lock());
    let (cwd, env) = match result {
        Ok(input) => input,
        Err(error) => {
            eprintln!("preflight-process: {error}");
            return 1;
        }
    };
    if command.is_empty() {
        eprintln!("preflight-process requires a command");
        return 1;
    }
    let request = Request {
        command: command.to_vec(),
        cwd,
        env,
    };
    if request.env.contains_key(BINDING)
        && matches!(command, [cargo, verb, ..]
        if cargo == "cargo" && matches!(verb.as_str(), "build" | "check" | "clippy" | "test" | "nextest"))
    {
        let step = if command[1] == "build"
            && command.windows(2).any(|pair| pair == ["-p", "pg-policy"])
            && command.iter().any(|arg| arg == "--message-format=json")
        {
            Step::PolicyBuild
        } else {
            Step::Rust
        };
        let (_, code, output, artifact) = admit(request, step);
        print!("{output}");
        if let Some(binary) = artifact {
            println!(
                "{}",
                json!({"reason": "compiler-artifact", "executable": binary,
                "target": {"name": "pg-policy", "kind": ["bin"]}})
            );
        }
        return if code < 0 { 128 - code } else { code };
    }
    match forward(request.process()) {
        Ok(code) => code,
        Err(error) => {
            println!("check: FAIL: {}: {error}", command[0]);
            1
        }
    }
}

/// Preserve the legacy combined command stream and its timeout owner.
#[cfg(unix)]
fn forward(mut command: Command) -> io::Result<i32> {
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

/// Preserve the legacy combined command stream on Windows.
#[cfg(windows)]
fn forward(mut command: Command) -> io::Result<i32> {
    use std::os::windows::io::{AsHandle, OwnedHandle};
    let stdout: OwnedHandle = io::stdout().as_handle().try_clone_to_owned()?;
    command.stderr(stdout);
    Ok(command.status()?.code().unwrap_or(1))
}

/// Stage the CLI that the train tests need before their affected-test deadline starts.
pub(crate) fn train(input: Value) -> Result<Value, String> {
    let (root, env): (PathBuf, Environment) =
        serde_json::from_value(input).map_err(|error| error.to_string())?;
    let command = [
        "cargo",
        "build",
        "--locked",
        "--manifest-path",
        "rust/Cargo.toml",
        "-p",
        "plangraph-cli",
        "--bin",
        "plangraph",
        "--message-format=json",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let (_, _, text, binary) = admit(
        Request {
            command,
            cwd: root,
            env,
        },
        Step::TrainCliBuild,
    );
    eprint!("{text}");
    binary
        .map(|binary| json!(binary))
        .ok_or_else(|| "plangraph-cli build did not produce PLANGRAPH_TEST_CLI".into())
}
