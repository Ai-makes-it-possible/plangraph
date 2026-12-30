//! Exercise the imported batch landing gate in an isolated embedded Python process.
use pg_worker_core::{git::git, git_test_support};
use pyo3::{
    exceptions::{PyAssertionError, PyOSError},
    prelude::*,
    types::{PyCFunction, PyDict, PyTuple},
};
use std::{
    collections::BTreeMap,
    env, fs,
    path::Path,
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        Arc, Mutex,
    },
};

const CHILD: &str = "PG_MERGE_BATCH_WINDOWS_FIXTURE_CHILD";
const CLI: &str = env!("CARGO_BIN_EXE_plangraph");
const BRANCH: &str = "batch/docs";
const HOST: &str = "fixture";
const PRE_CANDIDATE: &str =
    "PARITY before ci-full: no PR labels, real affected selection, no result, transport or save";
const CANDIDATE_TRANSPORT: &str = "PARITY after ci-full: checkout CLI selected Windows, one fake bundle send followed by one fake remote request";
const CANDIDATE_SAVE: &str =
    "PARITY success line: one planner save captured the complete head and exact returned line";
const IMPORT: &str = "IMPORT both production identities unknown; unavailable queries=2; checkout Git launches=0; unexpected calls=0";
const IMPORT_QUERIES: [&[&str]; 2] = [&["--show-toplevel"], &["HEAD", "--abbrev-ref", "HEAD"]];
const WORKFLOW: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../.github/workflows/tests.yml"
));

/// Keep Python imports, callback bindings and environment in a private test process.
#[test]
fn docs_only_batch_runs_windows_only_as_the_ci_full_candidate() {
    if env::var_os(CHILD).is_some() {
        let root = env::current_dir().unwrap();
        let base = git(&root, &["rev-parse", "main"]).unwrap();
        let head = git(&root, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(head.len(), 40, "fixture has a complete Git head");
        let paths = git(&root, &["diff", "--name-only", "main...HEAD"]).unwrap();
        assert_eq!(paths, "a.md");
        Python::attach(|py| {
            if let Err(error) = exercise_gate(py, &root, &base, &head) {
                error.print(py);
                panic!("batch Windows fixture failed: {error}");
            }
        });
        return;
    }

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    super::git(root, &["init", "-q", "--template=", "-b", "main"]);
    fs::write(root.join("a.md"), "base\n").unwrap();
    super::git(root, &["add", "a.md"]);
    super::git(root, &["commit", "-qm", "base"]);
    super::git(root, &["checkout", "-qb", BRANCH]);
    fs::write(root.join("a.md"), "docs\n").unwrap();
    super::git(root, &["commit", "-qam", "docs"]);

    let mut child = Command::new(env::current_exe().unwrap());
    child.env_clear();
    for key in [
        "PATH",
        "SystemRoot",
        "LD_LIBRARY_PATH",
        "DYLD_FALLBACK_LIBRARY_PATH",
    ] {
        if let Some(value) = env::var_os(key) {
            child.env(key, value);
        }
    }
    git_test_support::configure(&mut child, root);
    let test = concat!(
        module_path!(),
        "::docs_only_batch_runs_windows_only_as_the_ci_full_candidate"
    );
    let (_, test) = test.split_once("::").unwrap();
    let output = child
        .env(CHILD, "1")
        // Resolve the standard library from the linked runtime, without discovering
        // a different Python installation on the PATH used for fixture Git commands.
        .env("PYTHONEXECUTABLE", root.join("embedded-python"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONNOUSERSITE", "1")
        .env("PYTHONSAFEPATH", "1")
        .env("TMPDIR", root)
        .env("TEMP", root)
        .env("TMP", root)
        .env("PLANGRAPH_CI_BIN", CLI)
        .env("PLANGRAPH_TEST_FLEET_SPAWND", CLI)
        .env("PLANGRAPH_WINDOWS_HOST", HOST)
        .args(["--exact", test, "--nocapture"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    print!("{stdout}");
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    assert!(stdout.lines().any(|line| line == "running 1 test"));
    assert!(stdout.lines().any(|line| line.ends_with(IMPORT)));
    assert!(stdout.lines().any(|line| line == PRE_CANDIDATE));
    assert!(
        output.status.success(),
        "isolated test failed: {}",
        output.status
    );
    assert!(stdout.contains("test result: ok. 1 passed; 0 failed"));
    assert!(stdout.lines().any(|line| line == CANDIDATE_TRANSPORT));
    assert!(stdout.lines().any(|line| line == CANDIDATE_SAVE));
}

#[derive(Default)]
struct SubprocessAudit {
    imported: AtomicBool,
    unavailable: AtomicUsize,
    unexpected: AtomicUsize,
    git_roots: Mutex<Vec<String>>,
    decisions: Mutex<Vec<String>>,
}

/// Allow disposable Git commands and checkout CLI decisions. Model unavailable Git for provenance.
fn guard_subprocesses<'py>(
    subprocess: &Bound<'py, PyModule>,
    checkout: &Path,
    root: &str,
) -> PyResult<Arc<SubprocessAudit>> {
    let original = subprocess.getattr("Popen")?.unbind();
    let checkout = checkout.to_owned();
    let root = root.to_owned();
    let audit = Arc::new(SubprocessAudit::default());
    let seen = Arc::clone(&audit);
    subprocess.setattr(
        "Popen",
        PyCFunction::new_closure(subprocess.py(), None, None, move |args, kwargs| {
            let command = args.get_item(0)?.extract::<Vec<String>>()?;
            let argv: Vec<_> = command.iter().map(String::as_str).collect();
            match argv.as_slice() {
                ["git", "-C", repo, "rev-parse", query @ ..]
                    if Path::new(repo) == checkout
                        && !seen.imported.load(Relaxed)
                        && IMPORT_QUERIES
                            .iter()
                            .position(|expected| query == *expected)
                            .is_some_and(|index| {
                                seen.unavailable
                                    .compare_exchange(index, index + 1, Relaxed, Relaxed)
                                    .is_ok()
                            }) =>
                {
                    return Err(PyOSError::new_err(
                        "fixture models unavailable checkout Git",
                    ));
                }
                [CLI, "ci", "data", operation @ ("full-required" | "select")]
                | [CLI, operation @ "windows-ci-commands"] => {
                    seen.decisions.lock().unwrap().push((*operation).to_owned())
                }
                ["git", "rev-parse", "HEAD"]
                | ["git", "diff", "--name-only", _]
                | ["git", "bundle", "create", _, "refs/heads/batch/docs"] => {
                    let cwd = kwargs.and_then(|kw| kw.get_item("cwd").unwrap());
                    let cwd = cwd.unwrap().extract::<String>()?;
                    assert_eq!(cwd, root, "Git uses the disposable repository");
                    seen.git_roots.lock().unwrap().push(cwd);
                }
                _ => {
                    seen.unexpected.fetch_add(1, Relaxed);
                    return Err(PyAssertionError::new_err(format!(
                        "blocked subprocess {argv:?}"
                    )));
                }
            }
            let spawn = original.bind(args.py());
            spawn.call(args, kwargs).map(Bound::unbind)
        })?,
    )?;
    Ok(audit)
}

/// Drive the actual imported gate and snapshot the planner's save arguments at call time.
fn exercise_gate(py: Python<'_>, root: &Path, base: &str, head: &str) -> PyResult<()> {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let tools = checkout.join("tools");
    let sys = py.import("sys")?;
    let ctypes = py.import("_ctypes")?;
    println!(
        "EMBEDDED PYTHON {} loads {}",
        py.version(),
        ctypes.getattr("__file__")?.extract::<String>()?
    );
    sys.getattr("path")?
        .call_method1("insert", (0, tools.to_str().unwrap()))?;
    let subprocess = py.import("subprocess")?;
    let root_text = root.to_str().unwrap();
    let audit = guard_subprocesses(&subprocess, checkout, root_text)?;
    let land = py.import("merge_batch_land")?;
    audit.imported.store(true, Relaxed);
    let modules = sys.getattr("modules")?;
    let provenance = modules.get_item("plangraph._loaded_identity")?;
    let source = provenance.getattr("__file__")?.extract::<String>()?;
    assert_eq!(
        Path::new(&source),
        checkout.join("src/plangraph/_loaded_identity.py")
    );
    let identity = provenance
        .getattr("LOADED_IDENTITY")?
        .cast_into::<PyTuple>()?;
    assert_eq!(identity.len(), 3);
    assert!(identity.iter().all(|field| field.is_none()));
    let spawner = modules.get_item("plangraph.spawner.git_guard")?;
    let code = spawner
        .getattr("CODE_IDENTITY")?
        .extract::<BTreeMap<String, Option<String>>>()?;
    assert_eq!(
        code,
        BTreeMap::from([("tree_sha".into(), None), ("tree_branch".into(), None)])
    );
    assert_eq!(audit.unavailable.load(Relaxed), IMPORT_QUERIES.len());
    assert_eq!(audit.unexpected.load(Relaxed), 0);
    assert!(audit.git_roots.lock().unwrap().is_empty());
    println!("{IMPORT}");
    let util = py.import("merge_batch_util")?;

    let attempts = Arc::new(AtomicUsize::new(0));
    let real_saves = Arc::clone(&attempts);
    util.setattr(
        "state_dir",
        PyCFunction::new_closure(py, None, None, move |_, _| -> PyResult<()> {
            real_saves.fetch_add(1, Relaxed);
            Err(PyAssertionError::new_err(
                "real save blocked at state_dir before any filesystem mutation",
            ))
        })?,
    )?;

    let saves = Arc::new(Mutex::new(Vec::new()));
    let snapshots = Arc::clone(&saves);
    // The imported gate resolves its save in the planner module.
    let plan = py.import("merge_batch_plan")?;
    plan.setattr(
        "save_state",
        PyCFunction::new_closure(py, None, None, move |args: &Bound<'_, PyTuple>, _| {
            let windows = args.get_item(0)?.get_item("windows")?;
            let saved_head = windows.get_item("head")?.extract::<String>()?;
            let saved_line = windows.get_item("line")?.extract::<String>()?;
            snapshots.lock().unwrap().push((saved_head, saved_line));
            Ok::<_, PyErr>(())
        })?,
    )?;

    let label_queries = Arc::new(AtomicUsize::new(0));
    let queried = Arc::clone(&label_queries);
    util.setattr(
        "gh_json",
        PyCFunction::new_closure(py, None, None, move |args: &Bound<'_, PyTuple>, _| {
            let argv = args.extract::<Vec<String>>()?;
            let expected = "pr view 5 --repo example/repo --json labels";
            assert!(argv.iter().map(String::as_str).eq(expected.split(' ')));
            queried.fetch_add(1, Relaxed);
            let labels = PyDict::new(args.py());
            let row = PyDict::new(args.py());
            row.set_item("name", "ci-full")?;
            labels.set_item("labels", [row])?;
            Ok::<_, PyErr>(labels.unbind())
        })?,
    )?;

    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&calls);
    let completed = subprocess.getattr("CompletedProcess")?.unbind();
    let transport =
        PyCFunction::new_closure(py, None, None, move |args: &Bound<'_, PyTuple>, _| {
            let (argv, input, timeout) = args.extract::<(Vec<String>, Option<String>, u64)>()?;
            if argv.first().is_some_and(|program| program == "scp") {
                assert!(
                    fs::metadata(&argv[2]).unwrap().len() > 0,
                    "real bundle exists when sent"
                );
            }
            recorded
                .lock()
                .unwrap()
                .push((argv.clone(), input, timeout));
            completed
                .bind(args.py())
                .call1((argv, 0, "test result: ok\n", ""))
                .map(Bound::unbind)
        })?;

    let state = PyDict::new(py);
    state.set_item("worktree", root_text)?;
    state.set_item("base", "main")?;
    state.set_item("base_head", base)?;
    state.set_item("head", head)?;
    state.set_item("branch", BRANCH)?;
    state.set_item("name", "fixture")?;
    let gate = land.getattr("windows_gate")?;
    assert!(
        gate.is(&plan.getattr("windows_gate")?),
        "landing imports the real planner gate"
    );
    let result = gate.call1((&state, WORKFLOW, &transport))?;
    assert_eq!(
        label_queries.load(Relaxed),
        0,
        "no label lookup without a PR"
    );
    assert!(result.is_none(), "unlabelled docs-only batch has no result");
    assert!(
        calls.lock().unwrap().is_empty(),
        "no transport before ci-full"
    );
    assert!(
        saves.lock().unwrap().is_empty() && !state.contains("windows")?,
        "no saved result before ci-full"
    );
    assert_eq!(attempts.load(Relaxed), 0, "no real save before ci-full");
    assert_eq!(
        *audit.decisions.lock().unwrap(),
        ["full-required", "select"],
        "checkout CLI takes affected selection"
    );
    println!("{PRE_CANDIDATE}");

    state.set_item("pr", 5)?;
    state.set_item("repo", "example/repo")?;
    // The persisted Windows result must identify Git HEAD even if the state is stale.
    state.set_item("head", base)?;
    let result = gate.call1((&state, WORKFLOW, &transport));
    let attempts = attempts.load(Relaxed);
    assert_eq!(audit.unexpected.load(Relaxed), 0);
    assert_eq!(*audit.git_roots.lock().unwrap(), [root_text; 5]);
    println!("SUBPROCESS checkout Git launches=0; unexpected calls=0; disposable Git launches=5");
    assert!(
        !root.join(".git/merge-batch").exists(),
        "no batch state directory created"
    );
    println!("NO-WRITE state_dir calls={attempts}; disposable Git state directory absent");
    let line = result?.extract::<String>()?;
    assert_eq!(attempts, 0, "intercepted the save before state path lookup");
    assert_eq!(
        label_queries.load(Relaxed),
        1,
        "one ci-full PR label lookup"
    );
    let expected = [
        "full-required",
        "select",
        "full-required",
        "windows-ci-commands",
    ];
    assert_eq!(
        *audit.decisions.lock().unwrap(),
        expected,
        "checkout CLI calls"
    );

    let calls = calls.lock().unwrap();
    let [(send, send_input, send_timeout), (remote, script, remote_timeout)] = calls.as_slice()
    else {
        panic!("expected exactly one bundle send followed by one remote command: {calls:?}");
    };
    let bundle = format!("train-{}.bundle", &head[..12]);
    assert_eq!(send.len(), 4, "bundle send argument count");
    assert_eq!(&send[..2], ["scp", "-q"], "bundle is sent first");
    assert_eq!(
        Path::new(&send[2]).file_name().unwrap().to_str().unwrap(),
        bundle,
        "bundle represents the fixture head"
    );
    assert_eq!(send[3], format!("{HOST}:{bundle}"));
    assert!(send_input.is_none());
    let expected = format!("ssh {HOST} powershell -NoProfile -NonInteractive -Command -");
    assert!(remote.iter().map(String::as_str).eq(expected.split(' ')));
    let script = script
        .as_deref()
        .expect("remote request carries the Windows commands");
    assert!(
        script.contains(head) && script.contains(&bundle),
        "remote request checks out the complete head from the sent bundle"
    );
    assert_eq!((*send_timeout, *remote_timeout), (3600, 3600));
    println!("{CANDIDATE_TRANSPORT}");

    let prefix = format!("windows ok head={} host={HOST} commands=", &head[..12]);
    let (commands, seconds) = line
        .strip_prefix(&prefix)
        .and_then(|tail| tail.split_once(" seconds="))
        .expect("returned Windows success line");
    assert!(commands.parse::<usize>().unwrap() > 0);
    assert!(seconds.parse::<u64>().is_ok());
    assert_eq!(
        *saves.lock().unwrap(),
        [(head.to_owned(), line)],
        "single planner save captured full head and exact returned result at call time"
    );
    println!("{CANDIDATE_SAVE}");
    Ok(())
}
