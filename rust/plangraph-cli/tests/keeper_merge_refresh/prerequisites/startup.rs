//! Configure, start and wait for a fixture Keeper daemon.
use pg_worker_core::test_process::{self, Child, Streams};
use serde_json::{json, Value};
use std::{
    fs, io,
    net::TcpListener,
    path::Path,
    process::{Command, Output},
    time::{Duration, Instant},
};
use ureq::Agent;

/// What a fixture daemon gets besides the repository.
#[derive(Default)]
pub struct Setup {
    pub extra: serde_json::Map<String, Value>,
    pub path: Option<std::path::PathBuf>,
    pub plain: bool,
}

/// Retry early daemon exit on a fresh port within one startup deadline.
pub(super) fn start_daemon(
    command: &Command,
    configure: impl Fn(u16),
    client: &Agent,
    token: &str,
    ready: Option<&Path>,
) -> io::Result<(Child, String)> {
    let deadline = Instant::now() + Duration::from_secs(25);
    for _ in 0..3 {
        test_process::checkpoint(deadline)?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        configure(port);
        drop(listener);
        if let Some(file) = ready.filter(|file| file.exists()) {
            fs::remove_file(file)?;
        }
        let mut daemon = test_process::start(command, Streams::Live)?;
        let base = format!("http://127.0.0.1:{port}");
        if wait_for_keeper(&mut daemon, client, &base, token, deadline, ready)? {
            return Ok((daemon, base));
        }
        daemon.stop()?;
    }
    Err(io::Error::other(
        "native Keeper exited during each startup attempt",
    ))
}

/// Write the daemon config with the mode required by the production loader.
pub(super) fn keeper_config(
    config: &Path,
    repo: &Path,
    schema: &str,
    reference: &str,
    port: u16,
    extra: &serde_json::Map<String, Value>,
) {
    use std::os::unix::fs::OpenOptionsExt;
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(config)
        .unwrap();
    let mut settings = json!({
        "pg_schema": schema, "bind": format!("127.0.0.1:{port}"),
        "repos": {"demo": {"path": repo, "ref": reference}}, "merge_scan": []
    });
    settings.as_object_mut().unwrap().extend(extra.clone());
    serde_json::to_writer(file, &settings).unwrap();
}

/// Wait for the native ready file; a daemon without hooks only has to answer.
fn wait_for_keeper(
    daemon: &mut Child,
    client: &Agent,
    base: &str,
    token: &str,
    deadline: Instant,
    ready: Option<&Path>,
) -> io::Result<bool> {
    loop {
        test_process::checkpoint(deadline)?;
        if daemon.exited()? {
            return Ok(false);
        }
        let up = match ready {
            Some(file) => file.exists(),
            None => client
                .get(format!("{}/v1/ready?fmt=json", base))
                .header("Authorization", format!("Bearer {}", token))
                .call()
                .is_ok_and(|reply| reply.status().is_success()),
        };
        if up {
            return Ok(!daemon.exited()?);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}
/// Extract the one-time test credential without putting it in assertion output.
pub(super) fn mint(output: Output) -> String {
    assert!(
        output.status.success(),
        "admin setup failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .find_map(|line| {
            line.split_once("token (shown once): ")
                .map(|(_, token)| token.to_owned())
        })
        .expect("fixture token missing")
}
