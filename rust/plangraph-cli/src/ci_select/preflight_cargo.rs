//! Bind and supervise the Cargo children owned by a preflight.
use pg_worker_core::{
    cargo_build_target,
    cargo_cache::{self, ExclusiveLease},
    run::record::new_run_id,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    io,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use super::{
    policy_key, preflight_disk,
    preflight_session::{commit, home, repository, Binding, Environment, BINDING},
};

const RETRY: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    PolicyBuild,
    TrainCliBuild,
    Rust,
}

impl Step {
    /// Select the executable to stage for build steps that feed another check.
    fn executable(self) -> Option<&'static str> {
        match self {
            Self::PolicyBuild => Some("pg-policy"),
            Self::TrainCliBuild => Some("plangraph"),
            Self::Rust => None,
        }
    }
}

struct Request {
    command: Vec<String>,
    cwd: PathBuf,
    env: Environment,
    stage: Option<PathBuf>,
    owner: u32,
    deadline: Instant,
}

struct Admission {
    binding: Binding,
    request: Request,
    step: Step,
    request_id: String,
    target_id: String,
    target_class: &'static str,
    pid: Option<u32>,
    exit: Option<(u64, Option<i32>)>,
    parent: platform::Owner,
}

type Outcome = (&'static str, i32, String, Option<PathBuf>);

impl Request {
    /// Preserve the caller's explicit environment without mutating the preflight process.
    fn process(&self) -> Command {
        let mut command = Command::new(&self.command[0]);
        command
            .env_clear()
            .envs(&self.env)
            .args(&self.command[1..])
            .current_dir(&self.cwd);
        command
    }
}

/// Bind a compiler request to the same physical path used by target cleanup.
fn admit(request: Request, step: Step, launcher_env: Option<&Environment>) -> Outcome {
    match prepare(request, step, launcher_env) {
        Ok((mut admission, target, pin)) => {
            let outcome = match platform::install() {
                Ok(()) => admission.execute(&target, &pin),
                Err(error) => failure("admission_failed", error),
            };
            admission.emit("terminal", outcome.0, admission.pid);
            outcome
        }
        Err(error) => failure("admission_failed", error),
    }
}

/// Read the session and mount pin supplied by the preflight launcher.
fn prepare(
    request: Request,
    step: Step,
    launcher_env: Option<&Environment>,
) -> Result<(Admission, PathBuf, cargo_build_target::Placement), String> {
    let parent = platform::Owner::watch(request.owner).map_err(|error| error.to_string())?;
    let launcher_env = launcher_env.unwrap_or(&request.env);
    let binding = match launcher_env.get(BINDING) {
        Some(binding) => serde_json::from_str(binding).map_err(|error| error.to_string())?,
        None => Binding::standalone(&request.cwd)?,
    };
    let pin = placement(&request, &binding, launcher_env)?;
    let selected = match step {
        Step::PolicyBuild => pin.primary.clone(),
        _ => request
            .env
            .get("CARGO_TARGET_DIR")
            .map_or_else(|| pin.primary.clone(), |value| request.cwd.join(value)),
    };
    let target = cargo_cache::physical_target(&selected).map_err(|error| error.to_string())?;
    let lock = cargo_cache::lease_lock_path(&target).map_err(|error| error.to_string())?;
    let target_id = format!("{:x}", Sha256::digest(physical_name(&lock)));
    let target_class = match step {
        Step::PolicyBuild => "policy",
        _ if cargo_cache::physical_target(&pin.primary)
            .is_ok_and(|primary| physical_name(&target) == physical_name(&primary)) =>
        {
            "shared"
        }
        _ => "private",
    };
    Ok((
        Admission {
            binding,
            request,
            step,
            request_id: new_run_id(),
            target_id,
            target_class,
            pid: None,
            exit: None,
            parent,
        },
        target,
        pin,
    ))
}

/// Reuse the launcher pin, or resolve the standalone checkout's primary target.
fn placement(
    request: &Request,
    binding: &Binding,
    launcher_env: &Environment,
) -> Result<cargo_build_target::Placement, String> {
    if let Some(pin) = launcher_env.get(cargo_build_target::PIN_ENV) {
        return serde_json::from_str(pin).map_err(|error| error.to_string());
    }
    if launcher_env.contains_key(BINDING) {
        return Err("preflight-cargo requires admitted Cargo placement".into());
    }
    let get = |key: &str| request.env.get(key).map(String::as_str);
    if let Some(mounts) = get(cargo_build_target::BUILD_MOUNTS).filter(|value| !value.is_empty()) {
        return cargo_build_target::resolve_requested_mounts(mounts, get)
            .map_err(|error| error.to_string());
    }
    let configured = request
        .env
        .get("PLANGRAPH_CARGO_TARGET_DIR")
        .or_else(|| request.env.get("CARGO_TARGET_DIR"));
    let home = home(get).map_or(binding.root.as_path(), Path::new);
    let primary =
        cargo_cache::shared_target_from(configured.map(std::ffi::OsStr::new), home, &request.cwd)
            .map_err(|error| error.to_string())?;
    Ok(cargo_build_target::Placement::legacy(primary))
}

/// Use an identical spelling for aliases of the same Windows lease file.
fn physical_name(path: &Path) -> Vec<u8> {
    if cfg!(windows) {
        path.to_string_lossy().to_lowercase().into_bytes()
    } else {
        path.as_os_str().as_encoded_bytes().to_vec()
    }
}

impl Admission {
    /// Keep stdout reserved for command output and flush every lifecycle row.
    fn emit(&self, phase: &str, reason: &str, pid: Option<u32>) {
        let (Some(base), Some(head)) = (&self.binding.base, &self.binding.head) else {
            return;
        };
        let row = json!({
            "version": 1, "request_id": self.request_id, "base": base,
            "head": head, "target_id": self.target_id, "target_class": self.target_class,
            "step": self.step, "phase": phase, "reason": reason, "at_ns": platform::now(),
            "pid": pid, "child_exit_ns": self.exit.map(|exit| exit.0),
            "exit_code": self.exit.and_then(|exit| exit.1),
        });
        let mut stderr = io::stderr().lock();
        let _ = writeln!(stderr, "PREFLIGHT_LEASE {row}");
        let _ = stderr.flush();
    }

    /// Check that the checkout and the requested source ref still identify the admitted inputs.
    fn stop_reason(&self) -> Option<&'static str> {
        if self.parent.cancelled() {
            return Some("cancelled");
        }
        let checkout = self.binding.checkout.as_deref()?;
        let binding = &self.binding;
        let Ok(repo) = repository(&binding.root) else {
            return Some("stale_head");
        };
        let matches = |revision, expected: &str| {
            commit(&repo, revision).is_ok_and(|actual| actual == expected)
        };
        let current = matches("HEAD", checkout)
            && binding
                .source
                .as_ref()
                .is_none_or(|(source, tip)| matches(source, tip));
        (!current).then_some("stale_head")
    }

    /// Wait for exclusive ownership without holding a lease between retries.
    fn acquire(
        &self,
        target: &Path,
        pin: &cargo_build_target::Placement,
    ) -> Result<ExclusiveLease, Outcome> {
        // Every step waits its turn for the bound the fleet states for a Cargo lease; a request
        // deadline that falls inside that wait ends it with the holder named.
        let asked = self
            .request
            .env
            .get(pg_worker_core::cargo_lease_wait::BOUND_ENV)
            .map(|value| value.to_string())
            .or_else(|| std::env::var(pg_worker_core::cargo_lease_wait::BOUND_ENV).ok());
        let end = Instant::now() + pg_worker_core::cargo_lease_wait::bound_of(asked.as_deref());
        if let Some(reason) = self.stop_reason() {
            return Err(failure(reason, "Cargo admission stopped"));
        }
        // The place in the line is taken before the first attempt, so a newcomer never passes a
        // waiter that came first.
        let mut line = pg_worker_core::cargo_lease_turn::Turn::join(target);
        let mut behind;
        let mut waiting = false;
        loop {
            if let Some(reason) = self.stop_reason() {
                return Err(failure(reason, "Cargo admission stopped"));
            }
            let ready = line.ready();
            behind = !ready;
            if waiting && Instant::now() >= end {
                return Err(failure(
                    "lease_timeout",
                    format!(
                        "cargo lease unavailable: target busy, {}",
                        cause(target, behind)
                    ),
                ));
            }
            if Instant::now() >= self.request.deadline {
                let held = if waiting {
                    format!(" while waiting for the lease: {}", cause(target, behind))
                } else {
                    String::new()
                };
                return Err(failure(
                    "child_failed",
                    format!("Cargo deadline expired before spawn{held}"),
                ));
            }
            if ready {
                match cargo_cache::try_preflight_lease(target, pin) {
                    Ok(Some(lease)) => return Ok(lease),
                    Ok(None) => (),
                    Err(error) => {
                        return Err(failure(
                            "admission_failed",
                            format!("cargo lease unavailable: {error}"),
                        ));
                    }
                }
            }
            if !waiting {
                waiting = true;
                self.emit("wait", "target_busy", None);
                let how = if line.kept() {
                    "waiting in order"
                } else {
                    "waiting, this host keeps no order"
                };
                eprintln!(
                    "PREFLIGHT_WAIT cargo target busy, {}, {how}",
                    cause(target, behind)
                );
            }
            let slice = RETRY.min(
                end.min(self.request.deadline)
                    .saturating_duration_since(Instant::now()),
            );
            line.wait(slice);
        }
    }

    /// Keep the cleanup lease through the child and any executable staging.
    fn execute(&mut self, target: &Path, pin: &cargo_build_target::Placement) -> Outcome {
        let _lease = match self.acquire(target, pin) {
            Ok(lease) => lease,
            Err(outcome) => return outcome,
        };
        if let Err(error) = preflight_disk::check(&self.binding.root, pin, &self.request.env) {
            return failure("admission_failed", error);
        }
        let mut command = self.request.process();
        command
            .env("CARGO_TARGET_DIR", target)
            .env("CARGO_BUILD_BUILD_DIR", target);
        if !self.request.env.contains_key("RUSTUP_TOOLCHAIN") {
            match pg_worker_core::env_check::pinned_channel(&self.binding.root) {
                Ok(Some(channel)) => {
                    command.env("RUSTUP_TOOLCHAIN", channel);
                }
                Ok(None) => (),
                Err(error) => return failure("admission_failed", error),
            }
        }
        let keydir = if matches!(self.step, Step::PolicyBuild) {
            match policy_key::target(&self.binding.root, target) {
                Ok(path) => {
                    command
                        .env("CARGO_TARGET_DIR", &path)
                        .env("CARGO_BUILD_BUILD_DIR", &path);
                    Some(path)
                }
                Err(error) => {
                    return failure(
                        "admission_failed",
                        format!("pg-policy cache key unavailable: {error}"),
                    )
                }
            }
        } else {
            None
        };
        let (reason, code, mut text, binary) = self.compile(command, keydir.as_deref(), pin);
        if let Err(error) = preflight_disk::check(&self.binding.root, pin, &self.request.env) {
            text.push_str(&format!("{error}\n"));
            return (
                if code == 0 {
                    "admission_failed"
                } else {
                    reason
                },
                1,
                text,
                None,
            );
        }
        (reason, code, text, binary)
    }
}

/// What keeps the request waiting: an earlier request in the line, or the holder of the lease.
fn cause(target: &Path, behind: bool) -> String {
    let holder = pg_worker_core::disk_runtime::lease_holder_line(target);
    if behind {
        format!("queued behind an earlier request; {holder}")
    } else {
        holder
    }
}

/// Return a red admission with its diagnostic.
fn failure(reason: &'static str, error: impl std::fmt::Display) -> Outcome {
    (reason, 1, format!("{error}\n"), None)
}

#[path = "preflight_cargo_platform.rs"]
mod platform;

#[path = "preflight_cargo_child.rs"]
mod child;

#[path = "preflight_cargo_commands.rs"]
mod commands;
pub(super) use commands::{caller_timeout, policy, policy_check, policy_command, process, train};
