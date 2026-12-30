//! Shared execution of writer checks and staging of the language-policy executable.
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[path = "writer_publish_items.rs"]
mod items;
#[path = "writer_publish_protected.rs"]
mod protected;
pub use items::TRAILER_SEPARATOR_CONFIG;
#[cfg(target_os = "linux")]
pub(crate) use protected::native_preparation_home;
pub use protected::{
    check, check_prepared, check_with, default_scrub_words, is_managed_repository,
    prepare_publication, private_remote, publication_git, python_interpreter,
    resolve_protected_base,
};
#[cfg(target_os = "linux")]
pub use protected::{export_native_preparation, NativePreparation};

pub const WRITER_MODEL: &str = "PG_WRITER_MODEL";
pub const WRITER_RUN_ID: &str = "PG_WRITER_RUN_ID";

/// A managed hook's private diagnostic for the current writer turn.
pub const COMMIT_REFUSAL: &str = "PG_WRITER_COMMIT_REFUSAL";

pub const MANAGED_HOOK_VERSION: &str = "plangraph-managed-writer-hooks/2";
pub(crate) const PREVIOUS_MANAGED_HOOK_VERSION: &str = "plangraph-managed-writer-hooks/1";

/// A declared model is a single launcher-selected token.
pub fn valid_writer_model(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    let claude = ["claude", "anthropic", "sonnet", "opus", "haiku", "fable"]
        .iter()
        .any(|marker| lower.contains(marker));
    (!claude
        || model.strip_prefix("claude-").is_some_and(|name| {
            !name.is_empty()
                && name.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || b".-".contains(&byte)
                })
        }))
        && !model.is_empty()
        && model
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(&byte))
}

/// Require the effective Git hooks to be the installed managed pair before a writer runs.
pub fn verify_managed_hooks(repository: &Path) -> Result<(), String> {
    let output = publication_git(repository)
        .args(["rev-parse", "--path-format=absolute", "--git-path", "hooks"])
        .output()
        .map_err(|_| "cannot resolve writer hooks")?;
    let instruction = "install managed hooks with commit-msg --install-managed CHECKOUT";
    if !output.status.success() {
        return Err(instruction.into());
    }
    let directory = repository.join(
        std::str::from_utf8(&output.stdout)
            .map_err(|_| instruction)?
            .trim_end(),
    );
    if fs::read_to_string(directory.join(".managed-version"))
        .ok()
        .as_deref()
        != Some(MANAGED_HOOK_VERSION)
    {
        return Err(instruction.into());
    }
    let commit = directory.join("commit-msg");
    let push = directory.join("pre-push");
    let contents = fs::read(&commit).map_err(|_| instruction)?;
    if fs::read(&push).map_err(|_| instruction)? != contents
        || !contents
            .windows(MANAGED_HOOK_VERSION.len())
            .any(|window| window == MANAGED_HOOK_VERSION.as_bytes())
    {
        return Err(instruction.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for hook in [commit, push] {
            if fs::metadata(hook)
                .map_err(|_| instruction)?
                .permissions()
                .mode()
                & 0o111
                == 0
            {
                return Err(instruction.into());
            }
        }
    }
    Ok(())
}

/// Names the push remote for `plangraph ci writer-gates`; a CLI without the name ignores it.
pub const WRITER_GATES_REMOTE: &str = "PLANGRAPH_WRITER_GATES_REMOTE";
/// Waiting in the host's build queue (an hour) and running (half an hour), for one gate command.
pub const GATE_COMMAND_LIMIT: Duration = Duration::from_secs(5_400);
pub const MANIFEST: &str = "rust/pg-policy/Cargo.toml";

/// Build and stage the Cargo-reported executable before invoking the policy wrapper.
fn build_policy(
    cargo: &mut Command,
    cwd: &Path,
    stage: Option<&Path>,
) -> Result<tempfile::TempPath, String> {
    crate::rust_build::configure_policy_probe(cargo);
    let output = crate::host_command::capture(
        cargo.current_dir(cwd).args([
            "build",
            "--quiet",
            "--locked",
            "--manifest-path",
            MANIFEST,
            "--bin",
            "pg-policy",
            "--message-format=json",
        ]),
        Duration::from_secs(540),
    )
    .map_err(|e| format!("build pg-policy: {e}"))?;
    let messages = || {
        output
            .stdout
            .split(|byte| *byte == b'\n')
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
    };
    if !output.status.success() {
        let diagnostics: String = messages()
            .filter(|row| row["reason"] == "compiler-message")
            .filter_map(|row| row["message"]["rendered"].as_str().map(str::to_owned))
            .collect();
        return Err(format!(
            "build pg-policy ({}):\n{diagnostics}{}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let executable = messages()
        .find(|row| {
            row["reason"] == "compiler-artifact"
                && row["target"]["name"] == "pg-policy"
                && row["target"]["kind"]
                    .as_array()
                    .is_some_and(|kinds| kinds.iter().any(|kind| kind == "bin"))
                && row["executable"].is_string()
        })
        .ok_or("Cargo did not report the pg-policy executable")?;
    let source = Path::new(
        executable["executable"]
            .as_str()
            .expect("checked executable"),
    );
    stage_executable(source, stage).map_err(|e| format!("stage pg-policy: {e}"))
}

/// Copy the admitted executable into an independently owned temporary file.
pub(crate) fn stage_executable(
    source: &Path,
    directory: Option<&Path>,
) -> std::io::Result<tempfile::TempPath> {
    let mut builder = tempfile::Builder::new();
    builder
        .prefix("pg-executable-")
        .suffix(std::env::consts::EXE_SUFFIX);
    let staged = directory
        .map_or_else(|| builder.tempfile(), |dir| builder.tempfile_in(dir))?
        .into_temp_path();
    fs::copy(source, &staged)?;
    Ok(staged)
}

pub type Lease = Option<Box<dyn std::any::Any>>;
pub type Checks = (String, Vec<crate::fast_check_stamp::Check>);
type Environment = Vec<(std::ffi::OsString, Option<std::ffi::OsString>)>;

/// Lease the host's shared Cargo target under the writer's build floor for policy preparation.
pub fn policy_lease(checkout: &Path, command: &mut Command) -> Result<Lease, String> {
    #[cfg(target_os = "linux")]
    if checkout.join(MANIFEST).is_file() {
        use crate::{cargo_build_target, cargo_cache};
        let build = cargo_build_target::resolve_writer().map_err(|error| error.to_string())?;
        command
            .env("CARGO_TARGET_DIR", &build.primary)
            .env("CARGO_BUILD_BUILD_DIR", &build.primary);
        return crate::cargo_lease_wait::wait_for_lease(
            &build.primary,
            crate::cargo_lease_wait::bound(),
            || cargo_cache::build_writer_lease(&build, &build.primary),
            |holder| {
                eprintln!("the gate policy build waits for a Cargo lease: {holder}");
                Ok(())
            },
        )
        .map(|lease| Some(Box::new(lease) as Box<dyn std::any::Any>))
        .map_err(|error| error.to_string());
    }
    let _ = (checkout, command);
    Ok(None)
}

/// Policy preparation can lease a writer mount that standalone Cargo would refuse.
#[cfg(all(test, target_os = "linux", debug_assertions, feature = "test-support"))]
#[test]
fn policy_lease_uses_the_writer_build_floor() {
    const FIXTURE: &str = "PG_TEST_POLICY_FLOOR_MOUNT";
    let Some(mount) = std::env::var_os(FIXTURE) else {
        let root = tempfile::tempdir().unwrap();
        let mount = root.path().canonicalize().unwrap().join("mount");
        let mut child = Command::new(std::env::current_exe().unwrap());
        crate::git_test_support::configure_publication_build(
            &mut child,
            &mount.join("plangraph/cargo-target"),
            &root.path().join("state"),
        );
        let output = child
            .args([
                "--exact",
                "writer_publish::policy_lease_uses_the_writer_build_floor",
            ])
            .env("XDG_CONFIG_HOME", root.path())
            .env_remove("PLANGRAPH_DISK_MIN_FREE_PERCENT")
            .env("PG_TEST_BUILD_MOUNT", &mount)
            .env(FIXTURE, &mount)
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{output:?}"
        );
        return;
    };
    let mount = Path::new(&mount);
    let target = mount.join("plangraph/cargo-target");
    fs::create_dir_all(&target).unwrap();
    let manifest = mount.join(MANIFEST);
    fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    fs::write(manifest, []).unwrap();
    let standalone = crate::cargo_build_target::resolve(None).unwrap_err();
    assert_eq!(standalone.kind(), std::io::ErrorKind::StorageFull);
    let mut cargo = Command::new("cargo");
    assert!(policy_lease(mount, &mut cargo).unwrap().is_some());
    assert!(cargo
        .get_envs()
        .any(|(key, value)| key == "CARGO_TARGET_DIR" && value == Some(target.as_os_str())));
}

/// Carry configured Cargo inputs from policy staging to every policy consumer.
fn apply_env(command: &mut Command, environment: &Environment) {
    for (key, value) in environment {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
}

/// Snapshot the caller's explicit environment changes for the Cargo build and gate commands.
fn configured_env(command: &Command) -> Environment {
    command
        .get_envs()
        .map(|(key, value)| (key.to_owned(), value.map(std::ffi::OsStr::to_owned)))
        .collect()
}

/// Identify steps that consume the policy, with new-code releasing the turn's lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    None,
    Docs,
    NewCode,
}

/// Own policy preparation and ordered receipts for one gate run.
pub struct CheckRunner<'a> {
    checkout: &'a Path,
    staged: Option<tempfile::TempPath>,
    prepared: Option<&'a Path>,
    lease: Lease,
    environment: Environment,
    checks: Checks,
}

impl<'a> CheckRunner<'a> {
    /// Start a turn using the checkout's policy inputs.
    pub fn new(checkout: &'a Path) -> Self {
        Self {
            checkout,
            staged: None,
            prepared: None,
            lease: None,
            environment: Vec::new(),
            checks: (String::new(), Vec::new()),
        }
    }

    /// Borrow protected policy which already holds its own preparation lease.
    fn prepared(checkout: &'a Path, binary: &'a Path) -> Self {
        Self {
            prepared: Some(binary),
            ..Self::new(checkout)
        }
    }

    /// Run one ordered gate, staging policy on first use and preserving its environment.
    pub fn run_step(
        &mut self,
        name: &str,
        child: &mut Command,
        policy: Policy,
        cargo: impl FnOnce() -> Command,
        lease: impl FnOnce(&mut Command) -> Result<Lease, String>,
        deadline: Option<Instant>,
    ) -> Result<(), String> {
        let started = Instant::now();
        if policy != Policy::None {
            if self.staged.is_none()
                && self.prepared.is_none()
                && self.checkout.join(MANIFEST).is_file()
            {
                self.lease = lease(child)?;
                self.environment = configured_env(child);
                let mut cargo = cargo();
                apply_env(&mut cargo, &self.environment);
                self.staged = Some(
                    build_policy(&mut cargo, self.checkout, None)
                        .map_err(|error| format!("{name}: {error}"))?,
                );
            }
            let executable = self.prepared.or(self.staged.as_deref());
            if let Some(executable) = executable {
                apply_env(child, &self.environment);
                child.env("PG_POLICY_BIN", executable);
            }
        }
        let output = retry_gate_timeout(name, || {
            crate::host_command::capture_with_environment_until(
                child.stdin(Stdio::null()),
                deadline.unwrap_or_else(|| Instant::now() + Duration::from_secs(120)),
            )
        });
        if policy == Policy::NewCode {
            drop(self.lease.take());
        }
        let output = output?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !output.status.success() {
            return Err(format!(
                "{name}: command failed ({}):\nstdout: {}\nstderr: {}",
                output.status,
                stdout.trim(),
                stderr.trim()
            ));
        }
        self.checks.0.push_str(&format!(
            "== {name} ({})\n{stdout}{stderr}\n",
            output.status
        ));
        self.checks.1.push(crate::fast_check_stamp::Check {
            label: name.trim_end_matches(".py").replace('_', "-"),
            rc: 0,
            seconds: started.elapsed().as_secs_f64(),
        });
        Ok(())
    }

    /// Return the ordered gate log and receipt rows, dropping any remaining lease.
    pub fn finish(self) -> Checks {
        self.checks
    }
}

/// Retry one gate invocation after a deadline, retaining a distinct infrastructure diagnosis.
fn retry_gate_timeout<T>(
    name: &str,
    mut run: impl FnMut() -> std::io::Result<T>,
) -> Result<T, String> {
    use std::io::ErrorKind::TimedOut;
    let result = match run() {
        Err(error) if error.kind() == TimedOut => run(),
        result => result,
    };
    result.map_err(|error| match error.kind() {
        TimedOut => format!("gate timed out: {name}"),
        _ => format!("{name}: {error}"),
    })
}

#[cfg(test)]
#[test]
/// An expired gate gets one retry and a second timeout is reported as infrastructure.
fn retry_timed_gate_once() {
    let mut calls = 0;
    let result = retry_gate_timeout::<()>("fixture", || {
        calls += 1;
        Err(std::io::ErrorKind::TimedOut.into())
    });
    assert_eq!(calls, 2);
    assert_eq!(result.unwrap_err(), "gate timed out: fixture");
}
