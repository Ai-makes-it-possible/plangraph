//! Select the dedicated PostgreSQL CI trial and check eligibility through listing.
use super::{NAME, SERVICE_ENV};
use pg_worker_core::test_process::{self, Streams};
use std::{
    env,
    process::Command,
    time::{Duration, Instant},
};
use url::Url;

const SNAPSHOT: &str = "keeper_snapshot_cache::lifecycle::keeper_snapshot_cache_coalesces_one_head";

/// Identify the CI job that owns the disposable PostgreSQL service.
pub(in crate::keeper_snapshot_cache) fn in_fixture_job() -> bool {
    env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
        && env::var("GITHUB_JOB").as_deref() == Ok("postgres-fixtures")
}

/// Validate the service address before any fixture connection is opened.
pub(super) fn ci_endpoint() -> Url {
    assert!(in_fixture_job(), "requires the PostgreSQL fixture job");
    let dsn = pg_worker_core::test_postgres::authorized_dsn().expect("CI fixture DSN is required");
    let mut endpoint = Url::parse(&dsn).expect("invalid CI fixture URI");
    assert!(
        endpoint.scheme() == "postgresql"
            && endpoint.host_str() == Some("localhost")
            && endpoint.port().is_some_and(|port| port != 0)
            && endpoint.path() == "/keeper"
            && endpoint.username() == "postgres"
            && endpoint.password().is_none()
            && endpoint.query().is_none()
            && endpoint.fragment().is_none(),
        "expected the job's disposable localhost service"
    );
    endpoint
        .set_host(Some("127.0.0.1"))
        .expect("fixture loopback host");
    endpoint
}

/// Verify independent eligibility for the local snapshot suite and the CI-only trial.
pub(in crate::keeper_snapshot_cache) fn keeper_send_timeout_selection_respects_ci_fixture() {
    for (mode, dsn, job, ignored) in [
        ("local DSN", true, None, &[NAME][..]),
        ("fixture job", true, Some("postgres-fixtures"), &[][..]),
        ("other CI job", true, Some("rust"), &[NAME][..]),
        ("local without DSN", false, None, &[NAME, SNAPSHOT][..]),
        (
            "fixture job without DSN",
            false,
            Some("postgres-fixtures"),
            &[NAME, SNAPSHOT][..],
        ),
    ] {
        assert_eq!(list(dsn, job, false), [NAME, SNAPSHOT], "{mode}");
        assert_eq!(list(dsn, job, true), ignored, "{mode} ignored selectors");
    }
}

fn list(dsn: bool, job: Option<&str>, ignored: bool) -> Vec<String> {
    let mut child = Command::new(env::current_exe().expect("storage-schema test executable"));
    child.args(["--list", "--exact", NAME, SNAPSHOT]);
    child
        .env_remove(SERVICE_ENV)
        .env_remove("GITHUB_ACTIONS")
        .env_remove("GITHUB_JOB");
    if dsn {
        child.env(SERVICE_ENV, "synthetic-list-only");
    }
    if let Some(job) = job {
        child.env("GITHUB_ACTIONS", "true").env("GITHUB_JOB", job);
    }
    if ignored {
        child.arg("--ignored");
    }
    let output = test_process::execute(
        &child,
        Instant::now() + Duration::from_secs(10),
        Streams::Capture,
    )
    .expect("list storage-schema trials");
    assert!(output.status.success(), "storage-schema listing failed");
    String::from_utf8(output.stdout)
        .expect("listing is UTF-8")
        .lines()
        .map(|line| line.strip_suffix(": test").expect("named trial").to_owned())
        .collect()
}
