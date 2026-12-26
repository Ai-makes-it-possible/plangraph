use super::{config::Config, stopped, CONTROL_TIMEOUT, TICK};
use pg_worker_core::host_command;
use std::{
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    time::Duration,
};

const RUNNER: &str = include_str!("../../../../../setup/runner.Dockerfile");
const PROXY: &str = include_str!("../../../../../setup/proxy.Dockerfile");
const JIT_ENV: &str = "ACTIONS_RUNNER_INPUT_JITCONFIG";
const GUARDS: &[&str] = &[
    "--cap-drop",
    "ALL",
    "--security-opt",
    "no-new-privileges",
    "--cpu-shares",
    "128",
    "--log-driver",
    "none",
];

pub(super) struct Network {
    inner: String,
    outer: String,
    proxy: String,
}

impl Network {
    /// Name resources for this invocation so teardown never targets another service.
    pub(super) fn new(name: &str) -> Self {
        Self {
            inner: format!("{name}-internal"),
            outer: format!("{name}-outer"),
            proxy: format!("{name}-proxy"),
        }
    }

    /// Create two IPv4 bridges and attach only Squid to both.
    pub(super) fn prepare(&self, image: &str) -> Result<(), &'static str> {
        for (name, extra) in [
            (
                self.inner.as_str(),
                &[
                    "--internal",
                    "--opt",
                    "com.docker.network.bridge.gateway_mode_ipv4=isolated",
                ][..],
            ),
            (self.outer.as_str(), &[][..]),
        ] {
            control(
                command()
                    .args(["network", "create", "--driver", "bridge", "--ipv6=false"])
                    .args(extra)
                    .arg(name),
                "create runner network",
            )?;
            if stopped() {
                return Err("interrupted during network setup");
            }
        }
        control(
            command()
                .args([
                    "run",
                    "--detach",
                    "--restart",
                    "on-failure",
                    "--pull",
                    "never",
                    "--name",
                    &self.proxy,
                    "--network",
                    &self.outer,
                ])
                .args(GUARDS)
                .args([
                    "--user",
                    "proxy",
                    "--memory",
                    "256m",
                    "--memory-swap",
                    "256m",
                    "--pids-limit",
                    "64",
                    image,
                ]),
            "start runner proxy",
        )?;
        control(
            command().args([
                "network",
                "connect",
                "--alias",
                "proxy",
                &self.inner,
                &self.proxy,
            ]),
            "connect runner proxy",
        )
    }

    /// Retire the proxy before removing the two bridges.
    pub(super) fn cleanup(&self) -> Result<(), &'static str> {
        let proxy = remove_container(&self.proxy);
        let inner = remove("network", &self.inner, &[]);
        let outer = remove("network", &self.outer, &[]);
        proxy.and(inner).and(outer)
    }

    /// Prepare one fresh container, passing the JIT value to Docker only in its environment.
    pub(super) fn create_runner(
        &self,
        cfg: &Config,
        image: &str,
        name: &str,
        jit: &str,
    ) -> Result<(), &'static str> {
        let mut docker = command();
        docker
            .args(["container", "create", "--rm", "--init", "--pull", "never"])
            .args(["--name", name, "--network", &self.inner, "--user", "runner"])
            .args(GUARDS)
            .args(["--memory", &cfg.memory, "--memory-swap", &cfg.memory])
            .args([
                "--pids-limit",
                &cfg.processes.to_string(),
                "--cpus",
                &cfg.cpus.to_string(),
            ])
            .args(["--env", JIT_ENV])
            .env(JIT_ENV, jit);
        // Docker's client config can inject host proxy settings unless each key is set.
        for key in [
            "http_proxy",
            "https_proxy",
            "ftp_proxy",
            "all_proxy",
            "no_proxy",
        ] {
            let value = match key {
                "http_proxy" | "https_proxy" => "http://proxy:3128",
                _ => "",
            };
            docker.args(["--env", &format!("{key}={value}")]);
            docker.args(["--env", &format!("{}={value}", key.to_ascii_uppercase())]);
        }
        control(docker.arg(image), "create runner container")
    }
}

/// Build from the embedded setup files with an otherwise empty context.
pub(super) fn build(cfg: &Config, proxy: bool) -> Result<String, &'static str> {
    let context = tempfile::tempdir().map_err(|_| "prepare runner image build context")?;
    let file = context.path().join("Dockerfile");
    let (image, source) = if proxy {
        (&cfg.proxy_image, PROXY)
    } else {
        (&cfg.runner_image, RUNNER)
    };
    std::fs::write(&file, source).map_err(|_| "write runner image build context")?;
    let mut docker = command();
    docker
        .env("DOCKER_BUILDKIT", "1")
        .args(["build", "--quiet", "--tag", image]);
    if proxy {
        docker.args([
            "--build-arg",
            &format!("ALLOWED_HOSTS={}", cfg.allowed_hosts.join(" ")),
        ]);
    }
    docker.arg(context.path());
    let source = if proxy {
        "build proxy image"
    } else {
        "build runner image"
    };
    let output = host_command::output(&mut docker, Duration::from_secs(300)).map_err(|_| source)?;
    let id = std::str::from_utf8(&output).map_err(|_| source)?.trim();
    // Use the resulting image ID so another build cannot move our tag under us.
    id.strip_prefix("sha256:")
        .filter(|hash| super::super::download::valid_hash(hash))
        .ok_or(source)?;
    Ok(id.to_owned())
}

/// Wait for this container's exit, or detach the client on a service stop.
pub(super) fn run_runner(name: &str) -> Result<(), &'static str> {
    if stopped() {
        return Ok(());
    }
    let mut docker = command()
        .args(["container", "start", "--attach", name])
        .process_group(0)
        .spawn()
        .map_err(|_| "start runner container")?;
    while !stopped() {
        match docker.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err("runner container exited unsuccessfully"),
            Ok(None) => std::thread::sleep(TICK),
            Err(_) => {
                let _ = docker.kill();
                let _ = docker.wait();
                return Err("wait for runner container");
            }
        }
    }
    let _ = docker.kill();
    let _ = docker.wait();
    Ok(())
}

/// Stop and remove a runner even if its attach client failed or was interrupted.
pub(super) fn remove_container(name: &str) -> Result<(), &'static str> {
    remove("container", name, &["--force"])
}

/// Treat already reclaimed resources as success, while distinguishing Docker failure.
fn remove(kind: &str, name: &str, args: &[&str]) -> Result<(), &'static str> {
    let failure = if kind == "container" {
        "remove container"
    } else {
        "remove runner network"
    };
    if control(command().args([kind, "rm"]).args(args).arg(name), failure).is_ok() {
        return Ok(());
    }
    // The container list uses Names, while network list uses Name.
    // Supply the appropriate formatter instead of relying on daemon error strings.
    let mut docker = command();
    docker.args([kind, "ls"]);
    let format = if kind == "container" {
        docker.arg("--all");
        "{{.Names}}"
    } else {
        "{{.Name}}"
    };
    docker.args(["--filter", &format!("name=^/?{name}$"), "--format", format]);
    let output = host_command::output(&mut docker, CONTROL_TIMEOUT).map_err(|_| failure)?;
    if output.is_empty() {
        Ok(())
    } else {
        Err(failure)
    }
}

/// Run bounded Docker commands without relaying any output from the daemon or jobs.
fn control(docker: &mut Command, failure: &'static str) -> Result<(), &'static str> {
    host_command::output(docker, CONTROL_TIMEOUT)
        .map(|_| ())
        .map_err(|_| failure)
}

/// Give each Docker client EOF, discard its output, and clear any inherited JIT value.
fn command() -> Command {
    let mut command = Command::new("docker");
    command
        .env_remove(JIT_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}
