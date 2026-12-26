//! One isolated GitHub Actions runner per job, with service-owned teardown.
mod config;
mod docker;
mod github;
#[cfg(test)]
mod tests;

use self::{config::Config, docker::Network, github::Repository};
use pg_worker_core::run::record::new_run_id;
use std::{
    num::NonZeroU64,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const CONTROL_TIMEOUT: Duration = Duration::from_secs(15);
const TICK: Duration = Duration::from_millis(100);
const USAGE: &str = "usage: plangraph runner container serve --config FILE";
static STOPPED: AtomicBool = AtomicBool::new(false);

/// Dispatch the opt-in Linux container runner with a required configuration file.
pub(super) fn run(args: &[String]) -> Result<i32, String> {
    let [verb, flag, file] = args else {
        return Err(USAGE.into());
    };
    if verb != "serve" || flag != "--config" {
        return Err(USAGE.into());
    }
    let cfg = Config::load(Path::new(file))?;
    install_signal_handlers()?;
    serve(&cfg).map(|()| 0)
}

/// Keep one container at a time, and retire its registration before starting another.
fn serve(cfg: &Config) -> Result<(), String> {
    let repo = Repository(&cfg.repository);
    repo.verify()?;
    let name = format!("pg-{}", new_run_id());
    let net = Network::new(&name);
    let Some(image) = prepare(cfg, &net).map_err(|error| format!("{error} ({name})"))? else {
        return Ok(());
    };
    let result = serve_jobs(cfg, &repo, &net, &image, &name);
    let cleanup = reclaim(|| net.cleanup());
    match (result, cleanup) {
        (Err(reason), Err(cleanup)) => Err(format!("{reason}; {cleanup} ({name})")),
        (Err(reason), _) | (_, Err(reason)) => Err(format!("{reason} ({name})")),
        _ => Ok(()),
    }
}

/// Retry image builds and network setup with bounded pauses before accepting any job.
fn prepare(cfg: &Config, net: &Network) -> Result<Option<String>, String> {
    let mut delay = Backoff::default();
    while !stopped() {
        let images = docker::build(cfg, false).and_then(|runner| {
            if stopped() {
                return Err("interrupted during image build");
            }
            docker::build(cfg, true).map(|proxy| (runner, proxy))
        });
        let reason = match images {
            _ if stopped() => break,
            Ok((runner, proxy)) => match net.prepare(&proxy) {
                Ok(()) => return Ok(Some(runner)),
                Err(reason) => {
                    reclaim(|| net.cleanup())?;
                    reason
                }
            },
            Err(reason) => reason,
        };
        delay.wait("setup", reason);
    }
    Ok(None)
}

/// Recheck eligibility for every JIT request, including requests after failures.
fn serve_jobs(
    cfg: &Config,
    repo: &Repository<'_>,
    net: &Network,
    image: &str,
    name: &str,
) -> Result<(), &'static str> {
    let mut delay = Backoff::default();
    for sequence in 1.. {
        if stopped() {
            break;
        }
        repo.verify()?;
        if stopped() {
            break;
        }
        let mut attempt = Attempt {
            name: format!("{name}-{sequence}"),
            id: None,
            container_requested: false,
        };
        let started = Instant::now();
        let result = attempt.run(cfg, repo, net, image);
        let cleanup = reclaim(|| attempt.cleanup(repo));
        eprintln!(
            "container runner {} outcome={} elapsed_ms={}",
            attempt.name,
            match (stopped(), result, cleanup) {
                (_, _, Err(_)) => "cleanup_failed",
                (true, _, _) => "stopped",
                (_, Err(_), _) => "failed",
                _ => "completed",
            },
            started.elapsed().as_millis()
        );
        cleanup?;
        match result {
            Ok(()) => delay = Backoff::default(),
            Err(reason) => delay.wait(&attempt.name, reason),
        }
    }
    Ok(())
}

struct Attempt {
    name: String,
    id: Option<NonZeroU64>,
    container_requested: bool,
}

impl Attempt {
    /// Finish the in-flight mutations before honoring a stop, so teardown can find them.
    fn run(
        &mut self,
        cfg: &Config,
        repo: &Repository<'_>,
        net: &Network,
        image: &str,
    ) -> Result<(), &'static str> {
        let (id, jit) = repo.register(&self.name, &cfg.label)?;
        self.id = Some(id);
        if stopped() {
            return Ok(());
        }
        self.container_requested = true;
        net.create_runner(cfg, image, &self.name, &jit)?;
        drop(jit);
        docker::run_runner(&self.name)
    }

    /// Stop the container before deleting the registration it can use.
    fn cleanup(&mut self, repo: &Repository<'_>) -> Result<(), &'static str> {
        if self.container_requested {
            docker::remove_container(&self.name)?;
            self.container_requested = false;
        }
        repo.remove(&self.name, self.id)
    }
}

/// Retry teardown a few times even during shutdown, reporting any remaining resource error.
fn reclaim(mut cleanup: impl FnMut() -> Result<(), &'static str>) -> Result<(), &'static str> {
    let mut delay = Backoff::default();
    for _ in 0..2 {
        match cleanup() {
            Ok(()) => return Ok(()),
            Err(reason) => {
                let pause = delay.next();
                eprintln!(
                    "container runner cleanup retry in {}s ({reason})",
                    pause.as_secs()
                );
                std::thread::sleep(pause);
            }
        }
    }
    cleanup()
}

#[derive(Default)]
struct Backoff(u64);

impl Backoff {
    /// Grow from one second to a maximum of one minute between failed attempts.
    fn next(&mut self) -> Duration {
        self.0 = (self.0 * 2).clamp(1, 60);
        Duration::from_secs(self.0)
    }

    /// Report the sanitized failure and interrupt the wait promptly on service shutdown.
    fn wait(&mut self, name: &str, reason: &str) {
        let pause = self.next();
        eprintln!(
            "container runner {name} retry in {}s ({reason})",
            pause.as_secs()
        );
        let deadline = Instant::now() + pause;
        while !stopped() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            std::thread::sleep(remaining.min(TICK));
        }
    }
}

/// Turn SIGTERM and SIGINT into a request to finish teardown.
fn install_signal_handlers() -> Result<(), String> {
    // SAFETY: the initialized sigaction points at a handler that only stores an atomic flag.
    unsafe {
        let mut action = std::mem::zeroed::<libc::sigaction>();
        action.sa_sigaction = signal_stop as *const () as usize;
        libc::sigemptyset(&mut action.sa_mask);
        for signal in [libc::SIGTERM, libc::SIGINT] {
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(format!(
                    "install runner stop handler: {}",
                    std::io::Error::last_os_error()
                ));
            }
        }
    }
    Ok(())
}

/// Record shutdown without doing any I/O in signal context.
extern "C" fn signal_stop(_: libc::c_int) {
    STOPPED.store(true, Ordering::Relaxed);
}

/// Check the shutdown request in service and child wait loops.
fn stopped() -> bool {
    STOPPED.load(Ordering::Relaxed)
}
