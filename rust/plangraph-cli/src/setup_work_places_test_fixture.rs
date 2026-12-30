//! Offline homes and commands for the work-place integration tests.
use std::{fs, path::Path, process::Command};

pub(super) struct Fixture {
    pub(super) home: tempfile::TempDir,
    pub(super) writers: std::path::PathBuf,
    pub(super) build: std::path::PathBuf,
    pub(super) settings: std::path::PathBuf,
}

impl Fixture {
    /// Make an isolated home with an initially usable site declaration.
    pub(super) fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let writers = home.path().join("writers");
        let build = home.path().join("build");
        let settings = home.path().join(".config/plangraph/hand-writer-reaper.env");
        for directory in [&writers, &build] {
            fs::create_dir(directory).unwrap();
        }
        let fixture = Self {
            home,
            writers,
            build,
            settings,
        };
        fixture.site(&fixture.build, &[]);
        fixture
    }

    /// Change only the site build choice and exclusion boundaries.
    pub(super) fn site(&self, build: &Path, blocked: &[&Path]) {
        fs::write(
            self.home.path().join("site.toml"),
            format!(
                "[work_places]\nhand_writer_root = {:?}\nbuild_root = {build:?}\nmust_not_grow = {blocked:?}\n",
                self.writers,
            ),
        ).unwrap();
    }

    /// Spawn the binary with fixture paths and no inherited configuration.
    pub(super) fn cli(&self, args: &[&str]) -> Command {
        let home = self.home.path();
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command
            .args(args)
            .env_clear()
            .current_dir(home)
            .env("HOME", home)
            .env("PATH", home)
            .env("PLANGRAPH_HOST_NAME", "fixture-host")
            .env("PLANGRAPH_SITE_CONFIG", home.join("site.toml"));
        command
    }

    /// Project an offline local registry for general setup and managed-seat tests.
    pub(super) fn registry(&self, repos: serde_json::Value) {
        let config = self.settings.parent().unwrap();
        fs::create_dir_all(config).unwrap();
        fs::write(config.join("hosts.json"), serde_json::json!({
            "version": 1, "self": "fixture-host", "hosts": [{
                "id": "fixture-host", "aliases": [], "transport": "local", "os": "linux",
                "state_dir": self.home.path().join("state"),
                "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1, "mem_floor_mb": 1024},
                "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1024,
                "roles": [], "repos": repos
            }]
        }).to_string()).unwrap();
    }

    /// The operator's already installed work-place assignments.
    pub(super) fn installed(&self) -> String {
        format!(
            "PLANGRAPH_HAND_WRITER_ROOT={}\nPLANGRAPH_HAND_WRITER_ROOTS={}\nPLANGRAPH_CARGO_TARGET_DIR={}\n",
            self.writers.display(), self.writers.display(), self.build.display()
        )
    }

    /// Run an explicit work-place check or apply.
    pub(super) fn component(&self, mode: &str) -> Command {
        self.cli(&["setup", mode, "--component", "work-places"])
    }

    /// Preview the same writer that explicit apply uses.
    pub(super) fn preview(&self) -> Command {
        self.cli(&["setup", "apply", "--component", "work-places", "--dry-run"])
    }
}

/// Return the CLI status and diagnostics without consulting the operator's configuration.
pub(super) fn result(command: &mut Command) -> (i32, String) {
    let output = command.output().unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

/// Check a setup diagnostic without relying on unrelated row ordering.
pub(super) fn check_rows(rows: &str, diagnostic: &str) {
    assert!(rows.contains(diagnostic), "{rows}");
}

/// Verify the exact refusal and the absence of any promised additions.
pub(super) fn refused(command: &mut Command, diagnostic: &str) {
    let (code, rows) = result(command);
    assert_eq!(code, 1, "{rows}");
    assert!(rows.contains(diagnostic), "{rows}");
    assert!(!rows.contains("would-add"), "{rows}");
}
