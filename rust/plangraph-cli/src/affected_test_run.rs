//! Execute a Python selector's affected-test plan in bounded, owned groups.
mod outcome;
#[cfg(target_os = "linux")]
mod owner;
mod postgres;
mod process;

use process::Streams;
use serde::Deserialize;
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};

#[derive(Deserialize)]
struct Request {
    root: PathBuf,
    python: PathBuf,
    tests: Vec<String>,
    postgres_tests: Vec<String>,
    outcome_plugin: String,
    postgres_probe: String,
    local: bool,
    require_tests: bool,
    collect_only: bool,
    skip_postgres: bool,
    fleet_spawnd_prebuilt: bool,
    loud: bool,
    maxfail: u32,
    workers: String,
    xdist: bool,
}

#[derive(Default)]
struct Batches {
    codes: Vec<i32>,
    early: i32,
}

impl Batches {
    fn code(&self) -> i32 {
        if self.early != 0 {
            return self.early;
        }
        self.codes
            .iter()
            .copied()
            .find(|&code| code != 0)
            .unwrap_or(0)
    }

    fn print(&self) {
        let failed = self.codes.iter().filter(|&&code| code != 0).count();
        println!(
            "AFFECTED rc={} batches={} failed={}",
            self.code(),
            self.codes.len(),
            failed.max(usize::from(self.early != 0))
        );
    }
}

pub fn run() -> i32 {
    let mut bytes = Vec::new();
    let mut batches = Batches::default();
    #[cfg(target_os = "linux")]
    let owner = owner::Owner::register();
    #[cfg(target_os = "linux")]
    let owner_path = owner.as_ref().map(|owner| owner.path().to_owned());
    #[cfg(not(target_os = "linux"))]
    let owner_path = None;
    let result = (|| {
        io::stdin().take(16 * 1024 * 1024).read_to_end(&mut bytes)?;
        let request = serde_json::from_slice::<Request>(&bytes)?;
        process::install_signal_handlers()?;
        let result = execute(&request, owner_path, &mut batches);
        let cleanup = process::cleanup();
        result.and(cleanup)
    })();
    if let Err(error) = result {
        let reason = error.kind();
        eprintln!("affected-tests: {error}");
        batches.early = match reason {
            io::ErrorKind::TimedOut => 124,
            io::ErrorKind::Interrupted => 130,
            _ => 1,
        };
    }
    #[cfg(target_os = "linux")]
    if let Some(owner) = owner {
        if let Err(error) = owner.finish(batches.code()) {
            eprintln!("affected-tests: could not finalize cleanup record: {error}");
            batches.early = 1;
        }
    }
    batches.print();
    batches.code()
}

struct Runner<'a> {
    request: &'a Request,
    started: Instant,
    deadline: Instant,
    scratch: tempfile::TempDir,
    _lease: Option<fs::File>,
    attempt: usize,
    parallel: Vec<String>,
    pythonpath: std::ffi::OsString,
    path: std::ffi::OsString,
    git_vars: Vec<String>,
    fleet: Option<PathBuf>,
    owner_path: Option<PathBuf>,
}

const POSTGRES_ENV: [&str; 3] = ["PLANGRAPH_TEST_PG_DSN", "PG_DSN", "PG_KEEPER_BACKEND"];

fn execute(
    request: &Request,
    owner_path: Option<PathBuf>,
    batches: &mut Batches,
) -> io::Result<()> {
    if request.tests.is_empty() {
        println!("no affected tests");
        if request.require_tests {
            batches.codes.push(1);
        }
        return Ok(());
    }
    let mut runner = Runner::new(request, owner_path)?;
    let mut probe = runner.python();
    probe.args(["-c", "import pytest"]);
    if !runner.capture(&probe)?.status.success() {
        eprintln!(
            "FAIL pytest-missing: {}; install pytest in this interpreter",
            request.python.display()
        );
        batches.early = 1;
        return Ok(());
    }

    let fleet = request.local
        && !request.collect_only
        && request
            .tests
            .iter()
            .any(|test| test == "tests/test_fleet_snapshot.py");
    if fleet {
        let code = runner.prepare_fleet()?;
        if code != 0 {
            batches.early = code;
            return Ok(());
        }
    }
    if request.collect_only {
        let mut args = vec!["--durations=30".into(), "--collect-only".into()];
        args.extend(maxfail(request.maxfail));
        args.extend(request.tests.iter().cloned());
        let result = runner.pytest(&args, Streams::Live, None, false)?;
        batches.early = result.code;
        runner.print_wall();
        return Ok(());
    }
    fs::write(
        runner.scratch.path().join("affected_outcomes.py"),
        &request.outcome_plugin,
    )?;
    let keeper = if request.local {
        request.postgres_tests.as_slice()
    } else {
        &[]
    };
    let primary: Vec<_> = request
        .tests
        .iter()
        .filter(|path| !keeper.contains(path))
        .cloned()
        .collect();
    let mut initial = outcome::Results::default();
    if !primary.is_empty() {
        let first_hash = outcome::tree_hash(&request.root);
        let mut args = runner.parallel.clone();
        args.push("--durations=30".into());
        if !request.loud {
            args.extend(quiet());
            args.push("--durations-min=1.0".into());
        }
        args.extend(maxfail(request.maxfail));
        args.extend(primary);
        initial = runner.pytest(&args, Streams::Live, None, true)?;
        runner.print_wall();
        runner.rerun(&mut initial, first_hash)?;
        batches.codes.push(initial.code);
    } else {
        runner.print_wall();
    }
    let mut keeper_passed = false;
    if !keeper.is_empty() && !request.skip_postgres {
        if let Some(code) = postgres::execute(&mut runner, keeper) {
            keeper_passed = code == 0;
            batches.codes.push(code);
        }
    }
    if request.require_tests
        && !initial.positive()
        && !keeper_passed
        && batches.codes.iter().all(|&code| code == 0)
    {
        batches.codes.push(1);
    }
    Ok(())
}

fn maxfail(max: u32) -> Vec<String> {
    if max == 0 {
        Vec::new()
    } else {
        vec!["--maxfail".into(), max.to_string()]
    }
}

fn quiet() -> [String; 3] {
    ["-q", "--tb=short", "--no-header"].map(str::to_owned)
}

impl<'a> Runner<'a> {
    fn new(request: &'a Request, owner_path: Option<PathBuf>) -> io::Result<Self> {
        let started = Instant::now();
        let default = if request.local { 540 } else { 1500 };
        let seconds = match env::var("PG_AFFECTED_TIMEOUT_SECONDS") {
            Ok(value) => value
                .parse::<u64>()
                .ok()
                .filter(|value| (1..=86_400).contains(value))
                .ok_or_else(|| {
                    io::Error::other("PG_AFFECTED_TIMEOUT_SECONDS must be between 1 and 86400")
                })?,
            Err(_) => default,
        };
        let deadline = started + Duration::from_secs(seconds);
        let path = pg_worker_core::cargo_bin::child_path().unwrap_or_default();
        let cargo = if cfg!(windows) { "cargo.exe" } else { "cargo" };
        if !env::split_paths(&path).any(|directory| executable(&directory.join(cargo)))
            && request
                .tests
                .iter()
                .any(|name| selects_placement(&request.root.join(name)))
        {
            return Err(io::Error::other(
                "CARGO FAIL: cargo is required for selected placement tests",
            ));
        }
        let scratch = tempfile::Builder::new().prefix("pg-affected-").tempdir()?;
        let lease = scratch_lease(scratch.path())?;
        let git = process::execute(
            Command::new("git")
                .current_dir(&request.root)
                .args(["rev-parse", "--local-env-vars"]),
            deadline.min(Instant::now() + Duration::from_secs(30)),
            Streams::Capture,
        )
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("FAIL test-env: cannot discover Git repository bindings: {error}"),
            )
        })?;
        if !git.status.success() {
            return Err(io::Error::other(
                "FAIL test-env: cannot discover Git repository bindings",
            ));
        }
        let git_vars = String::from_utf8_lossy(&git.stdout)
            .lines()
            .map(str::to_uppercase)
            .chain(
                [
                    "GIT_PREFIX",
                    "GIT_NAMESPACE",
                    "GIT_CEILING_DIRECTORIES",
                    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
                ]
                .map(str::to_owned),
            )
            .collect();
        let parallel = if !request.collect_only && request.xdist {
            vec![
                "-n".into(),
                request.workers.clone(),
                "--dist".into(),
                "loadgroup".into(),
            ]
        } else {
            Vec::new()
        };
        let pythonpath = env::join_paths(
            [request.root.join("src")]
                .into_iter()
                .chain(env::var_os("PYTHONPATH").iter().flat_map(env::split_paths)),
        )
        .map_err(io::Error::other)?;
        Ok(Self {
            request,
            started,
            deadline,
            scratch,
            _lease: lease,
            attempt: 0,
            parallel,
            pythonpath,
            path,
            git_vars,
            fleet: None,
            owner_path,
        })
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(&self.request.root)
            .env("PATH", &self.path)
            .env("PYTHONPATH", &self.pythonpath);
        for (key, _) in env::vars_os() {
            let upper = key.to_string_lossy().to_uppercase();
            if upper.starts_with("GIT_CONFIG") || self.git_vars.contains(&upper) {
                command.env_remove(key);
            }
        }
        if let Some(owner) = &self.owner_path {
            command.env(pg_worker_core::run::record::HELPER_OWNER_ENV, owner);
        }
        if let Ok(executable) = env::current_exe() {
            command.env("PG_AFFECTED_RUNNER", executable);
        }
        command
    }

    fn python(&self) -> Command {
        self.command(&self.request.python)
    }

    fn capture(&self, command: &Command) -> io::Result<Output> {
        process::execute(
            command,
            self.deadline.min(Instant::now() + Duration::from_secs(30)),
            Streams::Capture,
        )
    }

    fn prepare_fleet(&mut self) -> io::Result<i32> {
        if !self.request.fleet_spawnd_prebuilt {
            println!("fleet tests: building pg-spawnd from the selected checkout");
            let mut cargo = self.command("cargo");
            cargo.current_dir(self.request.root.join("rust")).args([
                "build",
                "--locked",
                "-p",
                "pg-spawnd",
            ]);
            let status = process::execute(&cargo, self.deadline, Streams::Live)?.status;
            if !status.success() {
                return Ok(status.code().unwrap_or(1));
            }
        }
        let bin = self.scratch.path().join(if cfg!(windows) {
            "pg-spawnd.exe"
        } else {
            "pg-spawnd"
        });
        let mut prepare = self.python();
        prepare.arg("tests/_spawnd.py").arg(&bin);
        let status = process::execute(&prepare, self.deadline, Streams::Live)?.status;
        if status.success() {
            self.fleet = Some(bin);
        }
        Ok(status.code().unwrap_or(1))
    }

    fn print_wall(&self) {
        println!(
            "affected wall seconds: {:.3}",
            self.started.elapsed().as_secs_f64()
        );
    }

    fn pytest(
        &mut self,
        options: &[String],
        mode: Streams,
        database: Option<&str>,
        record: bool,
    ) -> io::Result<outcome::Results> {
        let index = self.attempt;
        self.attempt += 1;
        let mut command = self.python();
        command
            .args(["-m", "pytest", "--basetemp"])
            .arg(self.scratch.path().join(format!("pytest-{index}")));
        if self.request.local {
            for name in POSTGRES_ENV {
                command.env_remove(name);
            }
        }
        if let Some(dsn) = database {
            postgres::sanitize(&mut command);
            command
                .env("PG_DSN", dsn)
                .env("PG_KEEPER_BACKEND", "postgres");
        }
        if self.request.collect_only {
            command.env_remove("PYTEST_SHARD");
        }
        if let Some(bin) = &self.fleet {
            command.env("PLANGRAPH_TEST_FLEET_SPAWND", bin);
        }
        let record_file = self.scratch.path().join(format!("outcomes-{index}.json"));
        let timeouts = self.scratch.path().join(format!("timeouts-{index}"));
        if record {
            fs::create_dir(&timeouts)?;
            let pythonpath = env::join_paths(
                [self.scratch.path().to_path_buf()]
                    .into_iter()
                    .chain(env::split_paths(&self.pythonpath)),
            )
            .map_err(io::Error::other)?;
            command
                .args(["-p", "affected_outcomes"])
                .env("PYTHONPATH", pythonpath)
                .env("AFFECTED_OUTCOMES", &record_file)
                .env("PYTEST_TIMEOUT_DIR", &timeouts);
        }
        command.args(options);
        let output = process::execute(&command, self.deadline, mode)?;
        let code = output.status.code().unwrap_or(1);
        if record {
            outcome::read(&record_file, &timeouts, code, matches!(mode, Streams::Live))
        } else {
            Ok(outcome::Results {
                code,
                ..outcome::Results::default()
            })
        }
    }

    fn rerun(&mut self, initial: &mut outcome::Results, first: Option<[u8; 32]>) -> io::Result<()> {
        let failed = initial.ids("failed");
        let timed_out = initial.ids("timeout");
        if initial.code != 1
            || env::var_os("PG_AFFECTED_SINGLE_ATTEMPT").is_some_and(|v| !v.is_empty())
            || failed.is_empty()
            || failed.len() > 50
        {
            return Ok(());
        }
        let second = outcome::tree_hash(&self.request.root);
        let mut serial = Vec::new();
        if !self.parallel.is_empty() {
            serial.extend(["-n".into(), "0".into()]);
        }
        serial.extend(quiet());
        serial.extend(failed.iter().cloned());
        let low = self.pytest(&serial, Streams::Capture, None, true)?;
        let third = outcome::tree_hash(&self.request.root);
        let mut parallel = self.parallel.clone();
        parallel.extend(quiet());
        parallel.extend(failed.iter().cloned());
        let high = self.pytest(&parallel, Streams::Capture, None, true)?;
        let fourth = outcome::tree_hash(&self.request.root);
        let stable = first.is_some() && [second, third, fourth].iter().all(|hash| *hash == first);
        let flaky = outcome::labels(&failed, &low, &high, stable)
            .into_iter()
            .filter(|line| {
                println!("{line}");
                line.starts_with("FLAKY ")
            })
            .count();
        if flaky == failed.len()
            && timed_out.is_empty()
            && (self.request.maxfail == 0 || failed.len() < self.request.maxfail as usize)
        {
            println!("FLAKY-ONLY: {flaky} flaky test(s) do not fail the run");
            initial.code = 0;
        }
        Ok(())
    }
}

fn selects_placement(path: &Path) -> bool {
    if path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().contains("placement"))
    {
        return true;
    }
    let mut pending = vec![path.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
            if let Ok(kind) = entry.file_type() {
                if kind.is_dir() {
                    pending.push(entry.path());
                } else if entry.file_name().to_string_lossy().ends_with(".py")
                    && entry.file_name().to_string_lossy().contains("placement")
                {
                    return true;
                }
            }
        }
    }
    false
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|data| data.is_file() && data.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
}

fn scratch_lease(root: &Path) -> io::Result<Option<fs::File>> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let mut lease = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(".lease"))?;
        // SAFETY: this descriptor belongs to the new private scratch directory.
        if unsafe { libc::flock(lease.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error());
        }
        lease.write_all(b"plangraph-affected-pytest-v1\n")?;
        // SAFETY: the lease must survive exec alongside its pytest controller.
        if unsafe { libc::fcntl(lease.as_raw_fd(), libc::F_SETFD, 0) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(lease))
    }
    #[cfg(not(unix))]
    {
        let _ = root;
        Ok(None)
    }
}
