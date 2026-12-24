//! Plan and run the entry set of a pinned part.
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use pg_worker_core::git::git_bytes;
use serde::Serialize;
use serde_json::Value;

use super::{args::Args, selection};

pub(super) const REPLAY_RUNS: usize = 5;
pub(super) const ENVIRONMENTS: [&str; 4] = ["default", "postgres", "browser", "windows"];

#[derive(Serialize)]
struct Plan {
    paths: Vec<String>,
    suites: std::collections::BTreeMap<&'static str, bool>,
    python_tests: Vec<String>,
    rust_packages: Vec<String>,
    rust_tests: Vec<Vec<String>>,
    fallback: bool,
    windows: bool,
}

struct Checkout {
    root: PathBuf,
    tools: PathBuf,
    python: String,
}

/// Use the active Python test interpreter on the current platform.
fn python() -> String {
    std::env::var("PLANGRAPH_CI_PYTHON").unwrap_or_else(|_| {
        let executable = if cfg!(windows) {
            "python.exe"
        } else {
            "python3"
        };
        std::env::var_os("VIRTUAL_ENV")
            .map(PathBuf::from)
            .map(|path| {
                path.join(if cfg!(windows) { "Scripts" } else { "bin" })
                    .join(executable)
            })
            .filter(|path| path.is_file())
            .map_or_else(
                || executable.to_owned(),
                |path| path.to_string_lossy().into_owned(),
            )
    })
}

/// Take Python imports from the repo under test, ahead of inherited packages.
fn pythonpath(root: &Path) -> Result<OsString, String> {
    let existing = std::env::var_os("PYTHONPATH").unwrap_or_default();
    std::env::join_paths(std::iter::once(root.join("src")).chain(std::env::split_paths(&existing)))
        .map_err(|e| e.to_string())
}

/// Run an existing Python test tool that emits a JSON result.
fn python_json(checkout: &Checkout, command: &[String]) -> Result<Value, String> {
    let policy = std::env::current_exe().map_err(|e| e.to_string())?;
    let result = Command::new(&checkout.python)
        .arg(checkout.tools.join(&command[0]))
        .args(&command[1..])
        .current_dir(&checkout.root)
        .env("PYTHONPATH", pythonpath(&checkout.tools)?)
        .env("PLANGRAPH_CI_BIN", &policy)
        .env("PLANGRAPH_BIN", &policy)
        .output()
        .map_err(|e| e.to_string())?;
    if !result.status.success() {
        return Err(format!(
            "{}: {}",
            command[0],
            String::from_utf8_lossy(&result.stderr).trim()
        ));
    }
    serde_json::from_slice(&result.stdout).map_err(|e| format!("{}: {e}", command[0]))
}

/// Build the common affected Python test command for this exact diff.
fn affected(root: &Path, base: &str, head: &str) -> Vec<String> {
    [
        "tools/affected_tests.py",
        "--base",
        base,
        "--head",
        head,
        "--root",
        &root.to_string_lossy(),
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// Build the selection and commands from the exact part range.
fn plan(checkout: &Checkout, base: &str, head: &str) -> Result<Plan, String> {
    let root = &checkout.root;
    let raw = git_bytes(
        root,
        &["diff", "--name-only", "-z", &format!("{base}...{head}")],
    )
    .map_err(|e| e.to_string())?;
    let paths: Vec<_> = String::from_utf8_lossy(&raw)
        .split_terminator('\0')
        .map(str::to_owned)
        .collect();
    let mut suites = selection::select(&paths);
    let mut args = affected(root, base, head);
    args.push("--local".into());
    let python_tests: Vec<String> =
        serde_json::from_value(python_json(checkout, &args)?["tests"].clone())
            .map_err(|e| e.to_string())?;
    let fallback = suites[7] || python_tests.iter().any(|test| test == "tests");
    let rust_tests = super::entry_cargo::rust_plan(root, &paths)?;
    suites[2] |= !rust_tests.is_empty();
    let rust_packages = rust_tests
        .iter()
        .flat_map(|args| args.windows(2))
        .filter(|pair| pair[0] == "-p")
        .map(|pair| pair[1].clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let windows = suites[2];
    Ok(Plan {
        paths,
        suites: selection::KEYS.into_iter().zip(suites).collect(),
        python_tests,
        rust_packages,
        rust_tests,
        fallback,
        windows,
    })
}

/// Keep the native commands of the requested class or the whole entry set.
fn commands(
    plan: &Plan,
    class: &str,
    checkout: &Checkout,
    base: &str,
    head: &str,
) -> Result<Vec<Vec<String>>, String> {
    let mut steps = Vec::new();
    let strings = |args: &[&str]| {
        args.iter()
            .map(|arg| (*arg).into())
            .collect::<Vec<String>>()
    };
    if class == "ui" {
        let program = std::env::current_exe().map_err(|error| error.to_string())?;
        let program = program.to_string_lossy();
        return Ok(vec![strings(&[&program, "ci", "ui-check"])]);
    }
    if class == "browser" {
        return Ok(vec![strings(&[
            &checkout.python,
            "-m",
            "pytest",
            "-q",
            "tests/browser",
            "-m",
            "browser",
        ])]);
    }
    if class == "pytest-postgres" {
        let mut within = pg_worker_core::pytest_postgres::inventory(&checkout.root, head)
            .map_err(|error| error.to_string())?;
        // Pytest takes the contract directory as a suite, even when Git has no entries under it.
        let contract = "tests/contract";
        if checkout.root.join(contract).is_dir() && !within.iter().any(|path| path == contract) {
            within.insert(0, contract.to_owned());
        }
        if within.is_empty() {
            return Err("the pinned tree has no PostgreSQL tests".into());
        }
        let mut argv = strings(&["env", "PG_KEEPER_BACKEND=postgres", &checkout.python]);
        if plan.fallback {
            argv.extend(strings(&["-m", "pytest", "-q"]));
        } else {
            let mut spec = affected(&checkout.root, base, head);
            spec[0] = checkout.tools.join(&spec[0]).to_string_lossy().into_owned();
            argv.extend(spec);
            argv.push("--within".into());
        }
        argv.extend(within);
        if !plan.fallback {
            argv.push("--run".into());
        }
        return Ok(vec![argv]);
    }
    if !["rust", "rust-worker", "rust-spike"].contains(&class) {
        if plan.fallback {
            steps.push(strings(&[&checkout.python, "-m", "pytest", "tests", "-q"]));
        } else if !plan.python_tests.is_empty() {
            let mut argv = vec![checkout.python.clone()];
            let mut spec = affected(&checkout.root, base, head);
            spec[0] = checkout.tools.join(&spec[0]).to_string_lossy().into_owned();
            argv.extend(spec);
            argv.extend(strings(&["--local", "--run"]));
            steps.push(argv);
        }
    }
    if class != "pytest" {
        steps.extend(plan.rust_tests.iter().cloned());
    }
    Ok(steps)
}

/// Delegate changed-test replay to the existing entry replay engine.
fn replay(checkout: &Checkout, base: &str, head: &str, environment: &str) -> Result<bool, String> {
    let argv = [
        "tools/merge_batch_plan.py",
        "entry-replay",
        base,
        head,
        environment,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    let receipt = python_json(checkout, &argv)?;
    if receipt.is_null() {
        println!("entry-set replay: no changed tests apply in {environment}");
        return Ok(false);
    }
    println!(
        "entry-set replay: {}",
        receipt["record"].as_str().unwrap_or_default()
    );
    for test in receipt["flaky"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        eprintln!("FLAKY ({environment}): {test}");
    }
    for error in receipt["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        eprintln!("entry-set replay: {error}");
    }
    Ok(receipt["ok"] != true)
}

/// Run the part checks and report the plan before starting any tests.
pub(super) fn run(argv: &[String]) -> Result<bool, String> {
    let args = Args::parse(
        argv,
        &["run", "replay"],
        &[
            "base",
            "head",
            "root",
            "class",
            "environment",
            "python",
            "tools",
        ],
    )?;
    let root = Path::new(args.optional("root").unwrap_or("."))
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let tools = Path::new(args.optional("tools").unwrap_or("."))
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let checkout = Checkout {
        root,
        tools,
        python: args.optional("python").map_or_else(python, str::to_owned),
    };
    let root = &checkout.root;
    let (base, head) = (args.required("base")?, args.required("head")?);
    let class = args.optional("class").unwrap_or("entry-set");
    let environment = args.optional("environment").unwrap_or("default");
    if !(class == "entry-set" || selection::SUITES.contains(&class))
        || !ENVIRONMENTS.contains(&environment)
    {
        return Err("unknown entry-set class or replay environment".into());
    }
    let run = args.has("run");
    let mut failed = false;
    if args.has("replay") {
        failed = replay(&checkout, base, head, environment)?;
        if !run {
            return Ok(failed);
        }
    }
    if run
        && class == "pytest-postgres"
        && std::env::var_os("PG_DSN").is_none_or(|dsn| dsn.is_empty())
    {
        return Err("the pytest-postgres class needs PG_DSN for its test database".into());
    }
    let plan = plan(&checkout, base, head)?;
    println!(
        "{}",
        serde_json::to_string(&plan).map_err(|e| e.to_string())?
    );
    io::stdout().flush().map_err(|e| e.to_string())?;
    if run {
        let policy = std::env::current_exe().map_err(|e| e.to_string())?;
        for argv in commands(&plan, class, &checkout, base, head)? {
            let mut command = Command::new(&argv[0]);
            if argv[0] == "cargo" {
                command.current_dir(root.join("rust"));
            } else {
                command
                    .current_dir(root)
                    .env("PYTHONPATH", pythonpath(root)?)
                    .env("PLANGRAPH_BIN", &policy);
            }
            if !command
                .args(&argv[1..])
                .status()
                .map_err(|e| e.to_string())?
                .success()
            {
                eprintln!(
                    "entry-set: FAIL: {}",
                    argv.iter().take(4).cloned().collect::<Vec<_>>().join(" ")
                );
                failed = true;
            }
        }
    }
    Ok(failed)
}

/// The native entry command selects PostgreSQL tests from the pinned tree.
#[test]
fn round3_postgres_entry_uses_the_pinned_inventory() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let git = |args: &[&str]| {
        let out = pg_worker_core::git_test_support::command(root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "-qm", "empty inventory", "--allow-empty"]);
    let empty = git(&["rev-parse", "HEAD"]);
    std::fs::create_dir(root.join("tests")).unwrap();
    let pinned = root.join("tests/test_keeper_pinned.py");
    std::fs::write(&pinned, "# fixture").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "pinned"]);
    let head = git(&["rev-parse", "HEAD"]);
    std::fs::remove_file(&pinned).unwrap();
    std::fs::write(root.join("tests/test_keeper_untracked.py"), "# fixture").unwrap();
    let checkout = Checkout {
        root: root.into(),
        tools: root.into(),
        python: "unused".into(),
    };
    let plan = Plan {
        paths: Vec::new(),
        suites: Default::default(),
        python_tests: Vec::new(),
        rust_packages: Vec::new(),
        rust_tests: Vec::new(),
        fallback: true,
        windows: false,
    };
    let command = commands(&plan, "pytest-postgres", &checkout, &head, &head).unwrap();
    assert!(command[0]
        .iter()
        .any(|arg| arg == "tests/test_keeper_pinned.py"));
    assert!(!command[0]
        .iter()
        .any(|arg| arg == "tests/test_keeper_untracked.py"));
    assert_eq!(
        commands(&plan, "pytest-postgres", &checkout, &empty, &empty).unwrap_err(),
        "the pinned tree has no PostgreSQL tests"
    );
    std::fs::create_dir(root.join("tests/contract")).unwrap();
    let contract = commands(&plan, "pytest-postgres", &checkout, &empty, &empty).unwrap();
    assert_eq!(
        contract[0].last().map(String::as_str),
        Some("tests/contract")
    );
}

#[cfg(test)]
#[path = "entry_tests.rs"]
mod tests;
