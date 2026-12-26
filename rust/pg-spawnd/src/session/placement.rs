use super::{
    paths::{shell_quote, var},
    Request,
};
use pg_worker_core::{
    admission::{live, RunClass},
    host_command,
    host_probe::HostProbe,
    hosts::HostRegistry,
    run::record::new_run_id,
};
use serde_json::{json, Value};
use std::{
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

pub(super) struct Placement {
    local: String,
    hostname: String,
    hosts: Vec<Host>,
    worker: bool,
}

#[derive(Clone)]
pub(super) struct Host(Value);

impl Host {
    pub fn name(&self) -> &str {
        self.0["name"].as_str().unwrap_or_default()
    }
    fn ssh(&self) -> Option<&str> {
        self.0["ssh"].as_str()
    }
    fn enabled(&self) -> bool {
        self.0["enabled"].as_bool().unwrap_or(true)
    }
    fn last_resort(&self) -> bool {
        self.0["last_resort"].as_bool().unwrap_or(false)
    }

    fn ssh_command(&self, connect: u64) -> std::io::Result<Command> {
        let destination = self
            .ssh()
            .filter(|s| !s.is_empty() && !s.starts_with('-'))
            .ok_or_else(|| std::io::Error::other("invalid SSH destination"))?;
        let mut cmd = Command::new("ssh");
        cmd.env_remove("FLEET_FORWARDED");
        cmd.args([
            "-o",
            "BatchMode=yes",
            "-o",
            &format!("ConnectTimeout={connect}"),
            destination,
        ]);
        Ok(cmd)
    }

    pub fn bash(&self, command: &str) -> std::io::Result<Command> {
        let mut ssh = self.ssh_command(5)?;
        ssh.arg(format!("bash -lc {}", shell_quote(command)));
        Ok(ssh)
    }

    fn floor(&self) -> Result<u64, &'static str> {
        let floor = &self.0["memory_floor_gib"];
        if floor.is_null() {
            return Err("no memory floor");
        }
        let gib = floor
            .as_f64()
            .or_else(|| floor.as_str()?.trim().parse().ok())
            .or_else(|| floor.as_bool().map(|n| f64::from(u8::from(n))));
        let mb = gib.ok_or("invalid memory floor")? * 1024.0;
        if !mb.is_finite() || mb < 0.0 {
            return Err("invalid memory floor");
        }
        Ok(mb.ceil() as u64)
    }
}

impl Placement {
    pub fn new(request: &Request, policy: Option<&Value>) -> Self {
        let worker_role = (!request.args.respawn).then_some(request.args.role.as_str());
        Self::detect(policy, worker_role)
    }

    fn detect(policy: Option<&Value>, worker_role: Option<&str>) -> Self {
        let hostname = fs_hostname();
        let local = std::env::var("FLEET_LOCAL_HOST").unwrap_or_else(|_| hostname.clone());
        Self::with_hostname(policy, worker_role, local, hostname)
    }

    pub fn with_hostname(
        policy: Option<&Value>,
        worker_role: Option<&str>,
        local: String,
        hostname: String,
    ) -> Self {
        let hosts = crate::host_policy::hosts(policy)
            .cloned()
            .map(Host)
            .collect();
        let worker = worker_role.is_some_and(|role| is_worker_role(policy, role));
        Self {
            local,
            hostname,
            hosts,
            worker,
        }
    }

    pub fn local(&self, host: &Host) -> bool {
        self.local_name(host.name())
    }

    /// Recognize a local target before any candidate host probes run.
    pub fn local_name(&self, name: &str) -> bool {
        name_is_local(&self.local, name)
    }

    pub fn saved_local(&self, name: &str, selected: &Host) -> bool {
        name == selected.name() || name == self.local || name == self.hostname
    }

    pub fn policy_host<'a>(&self, host: &'a Host) -> Option<&'a str> {
        (!self.hosts.is_empty()).then(|| host.name())
    }

    /// Select the policy host that live admission chooses before the launcher uses it.
    pub fn choose(&self, request: &Request, forwarded: bool) -> Result<Host, String> {
        let mut explicit = request
            .args
            .option("host")
            .filter(|s| !s.is_empty())
            .or_else(|| request.spec["host"].as_str().filter(|s| !s.is_empty()));
        if explicit.is_none() && request.args.respawn && !self.hosts.is_empty() {
            explicit = Some(self.hosts.iter().find(|h| self.local(h)).ok_or(
                "respawn refused: this host is not in the placement policy and the saved spec names no host (set FLEET_LOCAL_HOST to its policy name)"
            )?.name());
        }
        let home = std::env::home_dir().ok_or("no home for the placement registry")?;
        let registry = live::registry(&home)?;
        let class = if matches!(request.args.role.as_str(), "orchestrate" | "orchestrator") {
            RunClass::SessionOrchestrate
        } else {
            RunClass::SessionAttended
        };
        if self.worker && !forwarded && var("FLEET_LAST_RESORT_REASON").is_none() {
            if let Some(name) = explicit {
                let host = self.named(name)?;
                if host.last_resort() {
                    let other = self.select(&registry, class, None, None);
                    if let Ok(other) = other {
                        if !other.last_resort() {
                            let role = &request.args.role;
                            let other = other.name();
                            return Err(format!("refused: {role} is a worker role and {other} has room; {name} is the last resort. Launch with --host {other} (worktree on that host), or set FLEET_LAST_RESORT_REASON=<why it must run here>"));
                        }
                    }
                }
            }
        }
        let run_id = (!request.args.dry && !forwarded).then(new_run_id);
        self.select(&registry, class, explicit, run_id.as_deref())
    }

    /// Apply the policy's explicit and disabled host rules before requesting live admission.
    pub(super) fn pool(&self, explicit: Option<&str>) -> Result<Vec<Host>, String> {
        if explicit.is_some() || self.hosts.is_empty() {
            return self
                .named(explicit.unwrap_or(&self.local))
                .map(|host| vec![host]);
        }
        let pool: Vec<_> = self
            .hosts
            .iter()
            .filter(|host| host.enabled())
            .cloned()
            .collect();
        if pool.is_empty() {
            return Err("no enabled host (no queue)".into());
        }
        Ok(pool)
    }

    /// Reserve and return exactly the registered target chosen by fleet admission.
    fn select(
        &self,
        registry: &HostRegistry,
        class: RunClass,
        explicit: Option<&str>,
        run_id: Option<&str>,
    ) -> Result<Host, String> {
        let pool = self.pool(explicit)?;
        let compare_windows =
            self.worker && explicit.is_none() && self.hosts.iter().any(Host::last_resort);
        let mut candidates = Vec::new();
        let mut targets = std::collections::BTreeMap::new();
        for target in pool {
            let name = target.name();
            let floor = if self.hosts.is_empty() {
                None
            } else {
                match target.floor() {
                    Ok(floor) => Some(floor),
                    Err(error) => {
                        eprintln!("skip {name}: {error}");
                        continue;
                    }
                }
            };
            let Some(host) = registry.resolve(name) else {
                eprintln!("skip {name}: host not registered");
                continue;
            };
            let local = self.local(&target);
            if local != (host.id == registry.self_host().id)
                || (!local && target.ssh() != host.ssh_route().as_deref())
            {
                eprintln!("skip {name}: session policy and registry routes disagree");
                continue;
            }
            let require_windows_memory =
                target.0["memory_source"] == "windows" && (!local || compare_windows);
            if targets.insert(host.id.as_str(), target).is_some() {
                return Err("duplicate registered session host".into());
            }
            candidates.push(live::Candidate {
                host,
                last_resort: self.worker && targets[host.id.as_str()].last_resort(),
                memory_floor_mb: floor,
                require_windows_memory,
            });
        }
        let state = pg_worker_core::spawn_state::resolve_state(None, |key| std::env::var_os(key))?;
        let fleet = live::Fleet::new(&state, registry, &candidates);
        let choice = live::place(&fleet, class, run_id, local_probe, None)
            .map_err(|error| format!("placement_unavailable: {error}"))?;
        for refusal in choice.refusals {
            eprintln!("skip {}: {}", refusal.host, refusal.reason);
        }
        if let Some(host) = choice.host {
            return targets
                .remove(host.as_str())
                .ok_or_else(|| "selected session host was not offered".into());
        }
        Err(format!(
            "placement_unavailable: {} (no queue)",
            choice.reason
        ))
    }

    fn named(&self, name: &str) -> Result<Host, String> {
        if let Some(host) = self.hosts.iter().find(|h| h.name() == name) {
            if host.enabled() || host.0["explicit_enabled"].as_bool() == Some(true) {
                return Ok(host.clone());
            }
            return Err(format!("refused host {name}: disabled"));
        }
        if self.hosts.is_empty() && (name == self.local || name == self.hostname) {
            return Ok(Host(json!({"name": name, "ssh": name})));
        }
        Err(format!("refused host {name}: unknown host"))
    }
}

/// Invoke the local probe entry point, including its native writer and drive measurements.
fn local_probe(id: &str) -> Option<HostProbe> {
    let program =
        pg_worker_core::env_check::find_cli("pg-spawnd", std::env::var_os("PATH").as_deref())
            .or_else(|| std::env::current_exe().ok())?;
    let bytes = host_command::output(
        Command::new(program)
            .stdin(Stdio::null())
            .args(["probe", "--json", "--host-id", id]),
        Duration::from_secs(5),
    )
    .ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Whether the policy lists `role` in `worker_roles`.
pub(super) fn is_worker_role(policy: Option<&Value>, role: &str) -> bool {
    policy
        .and_then(|p| p["worker_roles"].as_array())
        .is_some_and(|roles| roles.iter().any(|candidate| candidate == role))
}

/// Compatibility caller for the same live placement entry point, without a reservation.
pub(super) fn legacy_host(policy_path: &Path, explicit: Option<&str>) -> Result<String, String> {
    let policy = crate::host_policy::load(Some(policy_path))?;
    let placement = Placement::detect(policy.as_ref(), None);
    let home = std::env::home_dir().ok_or("no home for the placement registry")?;
    let registry = live::registry(&home)?;
    placement
        .select(&registry, RunClass::SessionAttended, explicit, None)
        .map(|host| host.name().to_owned())
}

/// Whether the policy host `name` is the machine called `local`; the shared coding host is
/// known under its policy name and under the kernel names `coding` and `code`.
pub(super) fn name_is_local(local: &str, name: &str) -> bool {
    name == local
        || (name == ["coding", "vm"].join(".")
            && matches!(local.split('.').next(), Some("coding" | "code")))
}

pub(super) fn fs_hostname() -> String {
    let mut name = [0u8; 256];
    // SAFETY: name is writable for its full length.
    if unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len()) } != 0 {
        return String::new();
    }
    String::from_utf8_lossy(name.split(|b| *b == 0).next().unwrap_or_default()).into_owned()
}
