use super::{
    paths::{shell_quote, var},
    Request,
};
use pg_worker_core::{
    admission::{self, live, RunClass},
    hosts::HostRegistry,
    run::record::new_run_id,
};
use serde_json::{json, Value};
use std::{path::Path, process::Command};

pub(super) struct Placement {
    local: String,
    hostname: String,
    hosts: Vec<Host>,
    worker: bool,
}

#[derive(Clone)]
pub(super) struct Host(Value);

mod selection;
pub(super) use selection::{ForwardedPlacement, Selected};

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
    pub fn choose(
        &self,
        request: &Request,
        is_forwarded: bool,
        forwarded: Option<ForwardedPlacement>,
        registry_path: Option<&Path>,
        home: &Path,
    ) -> Result<Selected, String> {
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
        let Some(registry_path) = registry_path else {
            let host = self.named(explicit.unwrap_or(&self.local))?;
            if forwarded.is_some() || !self.local(&host) {
                return Err("host registry is required for forwarded placement".into());
            }
            if !self.hosts.is_empty() {
                let floor = host.floor()?;
                let memory = std::fs::read_to_string("/proc/meminfo")
                    .ok()
                    .and_then(|text| pg_worker_core::host_probe::parse_meminfo(&text).ok())
                    .ok_or("local session memory unknown")?
                    .mem_available_mb;
                if memory < floor {
                    return Err(format!(
                        "{} below memory floor: {memory} MB available, floor {floor} MB (no queue)",
                        host.name()
                    ));
                }
            }
            return Ok(Selected { host, live: None });
        };
        let registry = live::registry_at(registry_path, home)?;
        let class = if matches!(request.args.role.as_str(), "orchestrate" | "orchestrator") {
            RunClass::SessionOrchestrate
        } else {
            RunClass::SessionAttended
        };
        let cwd = Path::new(&request.args.cwd);
        if self.worker && !is_forwarded && var("FLEET_LAST_RESORT_REASON").is_none() {
            if let Some(name) = explicit {
                let host = self.named(name)?;
                if host.last_resort() {
                    let other = self.select(&registry, registry_path, class, None, cwd, None);
                    if let Ok(other) = other {
                        if !other.host.last_resort() {
                            let role = &request.args.role;
                            let other = other.host.name();
                            return Err(format!("refused: {role} is a worker role and {other} has room; {name} is the last resort. Launch with --host {other} (worktree on that host), or set FLEET_LAST_RESORT_REASON=<why it must run here>"));
                        }
                    }
                }
            }
        }
        let mut selected = self.select(
            &registry,
            registry_path,
            class,
            explicit,
            cwd,
            forwarded.as_ref(),
        )?;
        let live = selected.live.as_mut().expect("registered selection");
        live.forwarded = is_forwarded;
        if !request.args.dry && !is_forwarded {
            live.evidence.run_id = Some(new_run_id());
        }
        Ok(selected)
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

    /// Preview the selected target and retain its original evidence for final admission.
    fn select(
        &self,
        registry: &HostRegistry,
        registry_path: &Path,
        class: RunClass,
        explicit: Option<&str>,
        cwd: &Path,
        forwarded: Option<&ForwardedPlacement>,
    ) -> Result<Selected, String> {
        let pool = self.pool(explicit)?;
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
            let require_windows_memory = target.0["memory_source"] == "windows";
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
        if let Some(evidence) = forwarded {
            if candidates.len() != 1
                || candidates[0].host.id != evidence.host
                || evidence.host != registry.self_host().id
            {
                return Err("forwarded placement does not match the local host".into());
            }
        }
        let fleet = live::Fleet::new(&state, registry, &candidates).with_checkout(cwd);
        let fleet = if let Some(evidence) = forwarded {
            fleet.with_readiness(&evidence.host, &evidence.readiness)
        } else {
            fleet
        };
        let readings = fleet
            .read(|id| live::local_probe(id, Some(cwd), registry_path))
            .map_err(|error| format!("placement_unavailable: {error}"))?;
        let mut request = readings.request(class);
        let choice = if let Some(id) = forwarded.and_then(|evidence| evidence.run_id.as_deref()) {
            live::recheck(&state, &request, id).map_err(|error| error.to_string())?
        } else {
            admission::ledger::preview(&state, &mut request).map_err(|error| error.to_string())?
        };
        for refusal in &choice.refusals {
            eprintln!("skip {}: {}", refusal.host, refusal.reason);
        }
        let id = choice
            .host
            .ok_or_else(|| format!("placement_unavailable: {} (no queue)", choice.reason))?;
        request.hosts.retain(|host| host.host == id);
        let readiness = request.hosts[0]
            .capabilities
            .clone()
            .ok_or("unknown: readiness")?;
        let host = targets
            .remove(id.as_str())
            .ok_or("selected session host was not offered")?;
        let evidence = ForwardedPlacement {
            host: id,
            run_id: forwarded.and_then(|evidence| evidence.run_id.clone()),
            readiness,
        };
        Ok(Selected {
            host,
            live: Some(selection::LiveSelection {
                state,
                request,
                evidence,
                forwarded: forwarded.is_some(),
            }),
        })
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

/// Whether the policy lists `role` in `worker_roles`.
pub(super) fn is_worker_role(policy: Option<&Value>, role: &str) -> bool {
    policy
        .and_then(|p| p["worker_roles"].as_array())
        .is_some_and(|roles| roles.iter().any(|candidate| candidate == role))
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
