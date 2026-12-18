//! Execute a Python selector's affected-test plan in bounded, owned groups.
mod outcome;
#[cfg(target_os = "linux")]
mod owner;
mod postgres;
mod process;
mod runner;
use process::Streams;
use runner::Runner;
use serde::Deserialize;
use std::{
    fs,
    io::{self, Read},
    path::PathBuf,
};

#[derive(Deserialize)]
struct Request {
    root: PathBuf,
    python: PathBuf,
    tests: Vec<String>,
    postgres_tests: Option<Vec<String>>,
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

/// Keep the first failed batch's exit even when subsequent batches succeed.
#[test]
fn affected_batches_preserve_the_first_failure() {
    for (codes, expected) in [(vec![1, 0], 1), (vec![0, 0], 0), (vec![0, 5], 5)] {
        assert_eq!(Batches { codes, early: 0 }.code(), expected);
    }
}

/// Print the bounded checkout identity for the compatibility selector's retry decisions.
pub fn print_tree_hash(root: &std::path::Path) -> i32 {
    use std::time::{Duration, Instant};
    if let Err(error) = process::install_signal_handlers() {
        eprintln!("affected tree hash: {error}");
        return 2;
    }
    let Some(hash) = outcome::tree_hash(root, Instant::now() + Duration::from_secs(10)) else {
        return 2;
    };
    for byte in hash {
        print!("{byte:02x}");
    }
    println!();
    0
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
    let classified;
    let keeper = if request.local {
        if let Some(paths) = &request.postgres_tests {
            paths.as_slice()
        } else {
            classified =
                pg_worker_core::pytest_postgres::selected_files(&request.root, &request.tests)?;
            classified.as_slice()
        }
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
        let first_hash = outcome::tree_hash(&request.root, runner.deadline);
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
