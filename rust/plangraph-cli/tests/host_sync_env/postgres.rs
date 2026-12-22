use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::Path,
    process::{Command, Output},
};

struct Fixture(tempfile::TempDir);

impl Fixture {
    /// Install controlled tools under a private home.
    fn new() -> Self {
        let fixture = Self(tempfile::tempdir().unwrap());
        for (name, body) in [
            ("initdb", "[ \"$1\" = --version ] && { echo 'initdb (PostgreSQL) 16.1'; exit; }; for a do if [ \"$prev\" = -D ]; then /bin/mkdir -p \"$a\"; umask 077; echo 16 > \"$a/PG_VERSION\"; for f in postgresql.conf pg_hba.conf pg_ident.conf postgresql.auto.conf; do : > \"$a/$f\"; done; fi; prev=$a; done; echo initialized >> \"$HOME/initialized\""),
            ("postgres", "test -f \"$HOME/working\" || exit 7; /bin/touch \"$HOME/live\"; trap '/bin/rm -f \"$HOME/live\"; exit 0' TERM INT; while :; do /bin/sleep 0.05; done"),
            ("pg_isready", "test -f \"$HOME/live\""),
            ("createdb", "exit 0"),
            ("psql", "test -f \"$HOME/live\" && echo \"$HOME/.local/state/plangraph/writer-test-postgres/data\""),
            ("python3", "test -f \"$HOME/client\""),
        ] {
            let path = fixture.0.path().join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(fixture.0.path().join("client"), "").unwrap();
        fixture
    }

    /// Run the actual host-sync entry with controlled subprocess tools.
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_host-sync"))
            .env_clear()
            .env("HOME", self.0.path())
            .env("PATH", self.0.path())
            .env("PG_BIN", self.0.path())
            .env("PLANGRAPH_TEST_PG_DSN", "inherited-value")
            .current_dir(self.0.path())
            .args(args)
            .output()
            .unwrap()
    }

    /// Locate the dedicated assignment without reading it into command output.
    fn assignment(&self) -> std::path::PathBuf {
        self.0
            .path()
            .join(".config/plangraph/writer-test-postgres.env")
    }
}

/// Assert neither stream emits the fixture connection string.
fn private(output: &Output, assignment: &Path) {
    let dsn = fs::read_to_string(assignment).unwrap();
    let (_, dsn) = dsn.trim_end().split_once('=').unwrap();
    for bytes in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains(dsn));
        assert!(!String::from_utf8_lossy(bytes).contains("inherited-value"));
    }
}

/// Cover failed provisioning, retries, idempotency and private-file refusal.
pub(super) fn install_is_private_and_retryable() {
    let fixture = Fixture::new();
    let install = || fixture.run(&["--install-env", "writer-test-postgres"]);
    assert!(!install().status.success());
    assert!(!fixture.assignment().exists());
    fs::write(fixture.0.path().join("working"), "").unwrap();
    for _ in 0..2 {
        let output = install();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        private(&output, &fixture.assignment());
        assert_eq!(
            fs::metadata(fixture.assignment())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let count = fs::read_to_string(fixture.0.path().join("initialized"))
        .unwrap()
        .lines()
        .count();
    assert!(count <= 2);
    fs::remove_file(fixture.assignment()).unwrap();
    symlink(fixture.0.path().join("working"), fixture.assignment()).unwrap();
    assert!(!install().status.success());
}

/// Cover unavailable fixtures, scoped child environment, output and exit status.
pub(super) fn selector_receives_private_dsn_only_in_child() {
    let fixture = Fixture::new();
    let run = || {
        fixture.run(&["--run-writer-test-postgres", "--", "/bin/sh", "-c",
        "test -n \"$PLANGRAPH_TEST_PG_DSN\" || exit 8; printf '%s\\n' \"$PLANGRAPH_TEST_PG_DSN\" >&2; echo selector-ran; exit 41"])
    };
    assert_ne!(run().status.code(), Some(41));
    fs::write(fixture.0.path().join("working"), "").unwrap();
    assert!(fixture
        .run(&["--install-env", "writer-test-postgres"])
        .status
        .success());
    fs::write(fixture.0.path().join("live"), "").unwrap();
    let output = run();
    assert_eq!(output.status.code(), Some(41));
    assert!(String::from_utf8_lossy(&output.stdout).contains("selector-ran"));
    private(&output, &fixture.assignment());
}
