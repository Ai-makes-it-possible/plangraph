//! Isolated PostgreSQL fixture and coverage receipt for selected Keeper tests.
use super::{executable, process, Runner, Streams, POSTGRES_ENV};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

pub(super) fn sanitize(command: &mut Command) {
    for (key, _) in env::vars_os() {
        let key = key.to_string_lossy();
        if POSTGRES_ENV.contains(&key.as_ref())
            || (key.starts_with("PG") && !key.starts_with("PG_"))
        {
            command.env_remove(key.as_ref());
        }
    }
}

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
    let authorized = env::var("PLANGRAPH_TEST_PG_DSN")
        .ok()
        .filter(|value| !value.is_empty());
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
    probe.args([
        "-c",
        "import psycopg; from psycopg.conninfo import conninfo_to_dict",
    ]);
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
        .map(|directory| Fixture::start(runner, &directory))
        .transpose()?;
    let dsn = authorized
        .as_deref()
        .or_else(|| fixture.as_ref().map(|db| db.dsn.as_str()))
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

fn tools(path: &std::ffi::OsStr) -> Option<PathBuf> {
    let mut candidates: Vec<_> = env::var_os("PG_BIN")
        .into_iter()
        .map(PathBuf::from)
        .chain(env::split_paths(path))
        .collect();
    for base in [
        "/usr/lib/postgresql",
        "/usr/local/pgsql",
        "/opt/homebrew/opt/postgresql@16",
    ] {
        candidates.push(Path::new(base).join("bin"));
        let mut installed: Vec<_> = fs::read_dir(base)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path().join("bin"))
            .collect();
        installed.sort_unstable_by(|a, b| b.cmp(a));
        candidates.extend(installed);
    }
    candidates.into_iter().find(|directory| {
        ["initdb", "postgres", "pg_isready", "createdb"]
            .iter()
            .all(|tool| executable(&directory.join(tool)))
    })
}

struct Fixture {
    child: process::Child,
    _root: tempfile::TempDir,
    dsn: String,
}

impl Fixture {
    fn start(runner: &Runner<'_>, tools: &Path) -> io::Result<Self> {
        let root = tempfile::Builder::new().prefix("pgkeeper-").tempdir()?;
        let data = root.path().join("data");
        let tool = |name| {
            let mut command = runner.command(tools.join(name));
            sanitize(&mut command);
            command
        };
        let complete = |command: &Command| {
            let output = process::execute(
                command,
                runner
                    .deadline
                    .min(Instant::now() + Duration::from_secs(60)),
                Streams::Capture,
            )?;
            if !output.status.success() {
                return Err(io::Error::other("PostgreSQL fixture tool failed"));
            }
            Ok(())
        };
        complete(
            tool("initdb")
                .arg("-D")
                .arg(&data)
                .args(["-U", "postgres", "--auth=trust"]),
        )?;
        let mut child = process::start(
            tool("postgres")
                .arg("-D")
                .arg(&data)
                .args(["-c", "listen_addresses=", "-k"])
                .arg(root.path()),
            Streams::Capture,
        )?;
        let ready_by = runner
            .deadline
            .min(Instant::now() + Duration::from_secs(60));
        loop {
            process::checkpoint(ready_by)?;
            if child.exited()? {
                return Err(io::Error::other("PostgreSQL fixture exited before startup"));
            }
            let result = process::execute(
                tool("pg_isready")
                    .arg("-h")
                    .arg(root.path())
                    .args(["-U", "postgres"]),
                ready_by.min(Instant::now() + Duration::from_secs(5)),
                Streams::Capture,
            )?;
            if result.status.success() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        complete(
            tool("createdb")
                .arg("-h")
                .arg(root.path())
                .args(["-U", "postgres", "keeper"]),
        )?;
        let host: String = root
            .path()
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .map(|byte| format!("%{byte:02X}"))
            .collect();
        Ok(Self {
            child,
            _root: root,
            dsn: format!("postgresql://postgres@/keeper?host={host}"),
        })
    }

    fn finish(mut self) -> io::Result<()> {
        self.child.stop().map(|_| ())
    }
}
