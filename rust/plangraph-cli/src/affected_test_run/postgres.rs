//! Isolated PostgreSQL fixture and coverage receipt for selected Keeper tests.
use super::{process, Runner, Streams};
pub(super) use pg_worker_core::test_postgres::sanitize;
use pg_worker_core::test_postgres::{authorized_dsn, tools, Fixture, PSYCOPG_PROBE};
use std::{
    io,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

pub(super) fn execute(runner: &mut Runner<'_>, files: &[String]) -> Option<i32> {
    let head = clean_head(&runner.request.root);
    let result = match database(runner, files) {
        Ok(code) => code,
        Err(error) => {
            eprintln!(
                "keeper-postgres: FAIL: fixture setup, preflight, or teardown failed ({:?})",
                error.kind()
            );
            Some(match error.kind() {
                io::ErrorKind::TimedOut => 124,
                io::ErrorKind::Interrupted => 130,
                _ => 1,
            })
        }
    };
    let head = if head == clean_head(&runner.request.root) {
        head
    } else {
        "workspace".into()
    };
    let result_name = match result {
        None => "skipped",
        Some(0) => "passed",
        Some(_) => "failed",
    };
    println!("KEEPER_POSTGRES head={head} result={result_name}");
    result
}

fn database(runner: &mut Runner<'_>, files: &[String]) -> io::Result<Option<i32>> {
    let authorized = authorized_dsn();
    let tools = if authorized.is_none() && cfg!(unix) {
        tools(&runner.path)
    } else {
        None
    };
    if authorized.is_none() && tools.is_none() {
        let reason = if cfg!(unix) {
            "no Postgres binaries on this host"
        } else {
            "private Unix socket fixture unavailable on this platform"
        };
        println!("keeper-postgres: SKIPPED: {reason} (set PG_BIN or PLANGRAPH_TEST_PG_DSN)");
        return Ok(None);
    }
    let mut probe = runner.python();
    sanitize(&mut probe);
    probe.args(["-c", PSYCOPG_PROBE]);
    if !runner.capture(&probe)?.status.success() {
        let status = if authorized.is_some() {
            "FAIL"
        } else {
            "SKIPPED"
        };
        println!(
            "keeper-postgres: {status}: Python cannot import psycopg with {}",
            runner.request.python.display()
        );
        return Ok(authorized.map(|_| 1));
    }
    let fixture = tools
        .map(|directory| Fixture::start(&directory, runner.deadline, |tool| runner.command(tool)))
        .transpose()?;
    let dsn = authorized
        .as_deref()
        .or_else(|| fixture.as_ref().map(Fixture::dsn))
        .expect("authorized database or disposable fixture");
    let mut reference = runner.python();
    sanitize(&mut reference);
    reference
        .args(["-c", &runner.request.postgres_probe])
        .env("PG_DSN", dsn)
        .env("PG_KEEPER_BACKEND", "postgres");
    let reference = process::execute(
        &reference,
        runner
            .deadline
            .min(Instant::now() + Duration::from_secs(15)),
        Streams::Capture,
    )?;
    let result = if !reference.status.success() {
        let reason = if reference.status.code() == Some(2) {
            "test DSN requires explicit host and database without service or hostaddr"
        } else {
            "reference request failed"
        };
        println!("keeper-postgres: FAIL: {reason}");
        Some(1)
    } else {
        let result = runner.pytest(files, Streams::Live, Some(dsn), true)?;
        if result.code == 0 && result.outcomes.is_empty() {
            println!("keeper-postgres: FAIL: no test outcomes recorded");
            Some(1)
        } else if result.code == 5
            || (result.code == 0 && result.outcomes.values().all(|outcome| outcome == "skipped"))
        {
            println!("keeper-postgres: SKIPPED: no selected PostgreSQL tests executed");
            None
        } else {
            Some(result.code)
        }
    };
    if let Some(fixture) = fixture {
        fixture.finish()?;
    }
    Ok(result)
}

fn clean_head(root: &Path) -> String {
    let git = |args: &[&str]| {
        let output = pg_worker_core::host_command::capture(
            Command::new("git")
                .current_dir(root)
                .args(args)
                .env("GIT_OPTIONAL_LOCKS", "0"),
            Duration::from_secs(10),
        )
        .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    if git(&["status", "--porcelain", "--untracked-files=all"]).as_deref() == Some("") {
        if let Some(head) = git(&["rev-parse", "HEAD"]) {
            return head;
        }
    }
    "workspace".into()
}
