//! Every tracked file `tools/split/build_examples.py` reads must select the examples test.
use std::{
    fs::{self, File, FileTimes},
    path::Path,
    process::Command,
    time::{Duration, Instant, SystemTime},
};

use pg_worker_core::{
    git::git_bytes,
    test_postgres::{self, Fixture, PSYCOPG_PROBE},
};

use super::selection::{example_input, is_text};

/// Run the generator over a copy of the tree and take its reads from the access times.
#[test]
fn every_file_the_examples_generator_reads_is_an_input() {
    let authorized = test_postgres::authorized_dsn();
    let tools = test_postgres::tools(&std::env::var_os("PATH").unwrap_or_default());
    if authorized.is_none() && tools.is_none() {
        eprintln!("SKIP examples inputs: no local PostgreSQL server tools or test DSN");
        return;
    }
    let mut probe = crate::test_python::command();
    if !probe
        .args(["-c", PSYCOPG_PROBE])
        .status()
        .unwrap()
        .success()
    {
        assert!(authorized.is_none(), "psycopg is required for the test DSN");
        eprintln!("SKIP examples inputs: psycopg is unavailable");
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let listing = git_bytes(&root, &["ls-files", "-z"]).unwrap();
    let files: Vec<&str> = std::str::from_utf8(&listing)
        .unwrap()
        .split_terminator('\0')
        .collect();
    let copy = tempfile::tempdir().unwrap();
    for path in &files {
        let to = copy.path().join(path);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(&to, fs::read(root.join(path)).unwrap()).unwrap();
    }
    // A second, read-only pass: closing a written file can wake a host scanner that reads it.
    for path in &files {
        let unread = FileTimes::new().set_accessed(SystemTime::UNIX_EPOCH);
        let file = File::open(copy.path().join(path)).unwrap();
        file.set_times(unread).unwrap();
    }
    let fixture = tools.filter(|_| authorized.is_none()).map(|tools| {
        let deadline = Instant::now() + Duration::from_secs(120);
        Fixture::start(&tools, deadline, |tool| Command::new(tool)).unwrap()
    });
    let mut generator = crate::test_python::command();
    test_postgres::sanitize(&mut generator);
    let dsn = authorized
        .as_deref()
        .or_else(|| fixture.as_ref().map(Fixture::dsn))
        .unwrap();
    let out = generator
        .current_dir(copy.path())
        .args(["tools/split/build_examples.py", "--check"])
        .env("PG_DSN", dsn)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env_remove("PG_SCHEMA")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let read: Vec<&str> = files
        .iter()
        .copied()
        .filter(|path| {
            let accessed = fs::metadata(copy.path().join(path)).unwrap().accessed();
            accessed.unwrap() != SystemTime::UNIX_EPOCH
        })
        .collect();
    for known in [
        "tools/split/build_examples.py",
        "examples/plans/orchard.yaml",
        "src/plangraph/web/page_template.html",
    ] {
        assert!(
            read.contains(&known),
            "the read of {known} was not recorded"
        );
    }
    // A text-only candidate runs no guard, so no file the generator reads may count as text.
    let missed: Vec<_> = read
        .iter()
        .filter(|path| !example_input(path) || is_text(path))
        .collect();
    assert!(
        missed.is_empty(),
        "would not run the examples test: {missed:?}"
    );
}
