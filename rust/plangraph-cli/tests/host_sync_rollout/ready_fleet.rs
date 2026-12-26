//! Two hosts of one fleet, their fake SSH and compilers, for the ready-built program tests.
use super::super::*;
use sha2::{Digest, Sha256};

/// The release workspace of the fixture, with one program that only a Keeper host installs.
const WORKSPACE: &str = "[workspace]\nmembers = [\"fixture\"]\n";

/// The marks that say which programs a release holds.
const MEMBER: &str = r#"[package]
name = "fixture"

[package.metadata.plangraph]
host-binaries = ["fixture-bin", "plangraph", "pg-spawnd"]
optional-host-binaries = ["pg-keeper-backup"]
"#;

/// Records every call, refuses on a host that must not compile, and otherwise builds.
const CARGO: &str = r#"#!/bin/sh
set -eu
echo "$*" >> "$HOME/compiled"
[ ! -e "$HOME/no-cargo" ] || exit 19
case " $* " in
  *' --bin pg-keeper-backup '*)
    mkdir -p "$CARGO_TARGET_DIR/release"
    printf '#!/bin/sh\nexit 0\n' > "$CARGO_TARGET_DIR/release/pg-keeper-backup"
    chmod 755 "$CARGO_TARGET_DIR/release/pg-keeper-backup" ;;
  *) exec "$HOME/../tools/building-cargo" "$@" ;;
esac
"#;

pub(super) const PROGRAMS: [&str; 3] = ["fixture-bin", "plangraph", "pg-spawnd"];
const RUNNING: &str = "#!/bin/sh\n# the running release\nexit 0\n";

/// Commit a small release workspace and leave the checkout behind it.
fn commit_workspace(fixture: &mut Fixture) {
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.tip]);
    fs::write(fixture.repo.join("rust/Cargo.toml"), WORKSPACE).unwrap();
    fs::create_dir_all(fixture.repo.join("rust/fixture")).unwrap();
    fs::write(fixture.repo.join("rust/fixture/Cargo.toml"), MEMBER).unwrap();
    Fixture::git_at(&fixture.repo, &["add", "rust"]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "release workspace",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    Fixture::git_at(
        &fixture.temp.path().join("origin"),
        &["fetch", "-q", fixture.repo.to_str().unwrap(), "main:main"],
    );
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
}

/// A canary and a receiving host that share one checkout, tool directory and receipt store.
pub(super) struct Fleet {
    pub(super) fixture: Fixture,
    canary: PathBuf,
}

impl Fleet {
    /// The receiving host is `second`; the canary `first` keeps its own home.
    pub(super) fn new() -> Self {
        Self::releasing(commit_workspace)
    }

    /// The same fleet for a release that activates through its own CLI, as this repository does.
    pub(super) fn handing_off() -> Self {
        let fleet = Self::releasing(|fixture| {
            super::super::timer_canary::candidate_cli_with_hook(fixture, "plangraph")
        });
        for name in [
            ".config/plangraph/host-roles",
            ".config/plangraph/handoff.json",
            "candidate-cli",
        ] {
            let contents = fs::read(fleet.fixture.home.join(name)).unwrap();
            if name == "candidate-cli" {
                write_executable(fleet.canary.join(name), contents);
            } else {
                fs::write(fleet.canary.join(name), contents).unwrap();
            }
        }
        fleet
    }

    /// Both hosts and their fake tools around the tip that `release` commits.
    fn releasing(release: fn(&mut Fixture)) -> Self {
        let mut fixture = Fixture::new();
        release(&mut fixture);
        let cargo = fixture.tools.join("cargo");
        fs::rename(&cargo, fixture.tools.join("building-cargo")).unwrap();
        write_executable(&cargo, CARGO);
        write_executable(
            fixture.tools.join("rustc"),
            "#!/bin/sh\necho rustc >> \"$HOME/compiled\"\nexit 19\n",
        );
        write_executable(
            fixture.tools.join("ssh"),
            format!(
                r#"#!/bin/sh
set -eu
echo "$*" >> "$HOME/ssh-calls"
[ ! -e "$HOME/ssh-down" ] || exit 255
while [ "$1" != -- ]; do shift; done
shift 2
[ "$1" = '~/.local/bin/plangraph' ] || exit 127
shift
HOME="$HOME/../canary" exec "{}" "$@"
"#,
                env!("CARGO_BIN_EXE_plangraph")
            ),
        );
        let canary = fixture.temp.path().join("canary");
        fs::create_dir(&canary).unwrap();
        controller::plant(&canary);
        fs::write(
            canary.join("pulls"),
            fs::read(fixture.home.join("pulls")).unwrap(),
        )
        .unwrap();
        let fleet = Self { fixture, canary };
        fleet.register(&fleet.canary, "first", Some("receive"));
        fleet.register(&fleet.fixture.home, "second", Some("receive"));
        fleet.fixture.configure("second", "first");
        fleet.fixture.checks(Some("success"));
        fs::write(
            fleet.canary.join("checks"),
            fs::read(fleet.fixture.home.join("checks")).unwrap(),
        )
        .unwrap();
        fs::write(fleet.fixture.home.join("no-cargo"), "").unwrap();
        fleet
    }

    /// Write the fleet registry as the host `own` under `home` reads it.
    pub(super) fn register(&self, home: &Path, own: &str, build: Option<&str>) {
        let host = |id: &str| {
            json!({
                "id": id, "aliases": [], "transport": "ssh",
                "ssh_target": format!("{id}.example.invalid"), "os": "linux",
                "state_dir": "/srv/fixture/state",
                "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1,
                         "max_sessions": 1, "mem_floor_mb": 1},
                "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1,
                "roles": ["orchestrate"],
                "repos": {"plangraph": {"root": self.fixture.repo,
                                      "worktrees_root": self.fixture.temp.path().join("lanes"),
                                      "remote": "origin", "import_roots": [], "cache_env": {}}}
            })
        };
        let mut second = host("second");
        if let Some(build) = build {
            second["build"] = build.into();
        }
        let config = home.join(".config/plangraph");
        fs::create_dir_all(&config).unwrap();
        fs::write(
            config.join("hosts.json"),
            json!({"version": 1, "self": own, "hosts": [host("first"), second]}).to_string(),
        )
        .unwrap();
    }

    /// Act as the canary, in its home and under its policy, then turn back to the receiving host.
    pub(super) fn as_canary<T>(&mut self, act: impl FnOnce(&Self) -> T) -> T {
        let receiver = std::mem::replace(&mut self.fixture.home, self.canary.clone());
        self.fixture.configure("first", "first");
        let result = act(self);
        self.fixture.home = receiver;
        self.fixture.configure("second", "first");
        result
    }

    /// One cycle of the canary, which leaves the shared checkout on the tip.
    pub(super) fn canary_cycle(&mut self) {
        let built = self.as_canary(|fleet| fleet.fixture.run());
        assert!(built.status.success(), "{built:?}");
    }

    /// The inbox findings of the canary that are not cleared.
    pub(super) fn canary_findings(&mut self) -> Vec<Value> {
        self.as_canary(Self::findings)
    }

    /// Put the shared checkout back for the receiving host.
    pub(super) fn rewind(&self) {
        Fixture::git_at(&self.fixture.repo, &["reset", "--keep", &self.fixture.base]);
    }

    /// Roll the tip out on the canary, then put the shared checkout back for the receiving host.
    pub(super) fn build(&mut self) {
        self.canary_cycle();
        self.rewind();
    }

    /// Where the canary keeps its sets.
    pub(super) fn sets(&self) -> PathBuf {
        self.canary.join(".local/state/plangraph/release-sets")
    }

    /// The canary's marker for a failed keep or prune.
    pub(super) fn keep_marker(&self) -> PathBuf {
        self.sets().with_file_name("keep-release-set-failed")
    }

    /// The set the canary keeps for the tip.
    pub(super) fn set(&self) -> PathBuf {
        self.sets().join(&self.fixture.tip)
    }

    /// Put a file where the canary keeps its sets, so that it cannot keep one.
    pub(super) fn block_sets(&self) {
        let sets = self.sets();
        fs::create_dir_all(sets.parent().unwrap()).unwrap();
        fs::write(sets, "").unwrap();
    }

    /// Record one more installed program in the canary's receipt, as a newer release's CLI does
    /// for a hook the canary's own CLI cannot read.
    pub(super) fn install_on_canary(&self, name: &str) {
        let bin = self.canary.join(".local/bin");
        write_executable(bin.join(name), RUNNING);
        let path = self
            .canary
            .join(".local/state/plangraph/release-built-tree.json");
        let mut receipt: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let mut record = receipt["binaries"]["plangraph"].clone();
        record["sha256"] = format!("{:x}", Sha256::digest(RUNNING.as_bytes())).into();
        receipt["binaries"][name] = record;
        fs::write(path, receipt.to_string()).unwrap();
    }

    /// The index of the kept set.
    pub(super) fn index(&self) -> Value {
        serde_json::from_slice(&fs::read(self.set().join("set.json")).unwrap()).unwrap()
    }

    /// Where the receiving host installs a program.
    pub(super) fn installed(&self, name: &str) -> PathBuf {
        self.fixture.home.join(".local/bin").join(name)
    }

    /// Give the receiving host a release it must keep while a set is refused.
    pub(super) fn running(&self) {
        fs::create_dir_all(self.installed("").as_path()).unwrap();
        for name in PROGRAMS {
            write_executable(self.installed(name), RUNNING);
        }
    }

    /// Nothing was activated: the checkout and the running programs are as they were.
    pub(super) fn unchanged(&self) {
        assert_eq!(
            Fixture::git_at(&self.fixture.repo, &["rev-parse", "HEAD"]),
            self.fixture.base
        );
        for name in PROGRAMS {
            assert_eq!(fs::read_to_string(self.installed(name)).unwrap(), RUNNING);
        }
        let state = self.fixture.home.join(".local/state/plangraph");
        assert!(!state.join("release-built-tree.json").exists());
        assert!(!state.join("rollout-restore.json").exists());
    }

    /// Whether the receiving host started cargo or rustc.
    pub(super) fn compiled(&self) -> bool {
        self.fixture.home.join("compiled").exists()
    }

    /// The inbox findings of the receiving host that are not cleared.
    pub(super) fn findings(&self) -> Vec<Value> {
        let inbox =
            self.fixture
                .command(&["oversight", "inbox", "--role", "attended-impl", "--json"]);
        assert!(inbox.status.success(), "{inbox:?}");
        let out = String::from_utf8(inbox.stdout).unwrap();
        let mut findings: Vec<Value> =
            serde_json::from_str(out.split_once('\n').unwrap().1).unwrap();
        findings.retain(|finding| finding["state"] != "cleared");
        findings
    }

    /// Make the current wait older than the time a rollout takes.
    pub(super) fn outlast_the_rollout(&self) {
        fs::File::options()
            .write(true)
            .open(
                self.fixture
                    .home
                    .join(".local/state/plangraph/release-set-wait"),
            )
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 3600))
            .unwrap();
    }

    /// Run a manual release command on the receiving host.
    pub(super) fn manual(&self, mode: &str, options: &[&str]) -> Output {
        fs::write(
            self.fixture.home.join(".config/plangraph/host-sync.json"),
            fs::read(&self.fixture.config).unwrap(),
        )
        .unwrap();
        let mut args = vec!["host-sync", mode, self.fixture.repo.to_str().unwrap()];
        args.extend(options);
        self.fixture.command(&args)
    }
}

/// A receiving host keeps its refusal status even when its scoped finding cannot be written.
#[test]
fn a_receiver_reports_busy_inbox_for_a_refused_set() {
    let mut fleet = Fleet::new();
    fleet.build();
    fs::write(fleet.set().join("set.json"), "{").unwrap();
    assert_eq!(fleet.fixture.run().status.code(), Some(1));
    let lock = fs::OpenOptions::new()
        .write(true)
        .open(
            fleet
                .fixture
                .home
                .join(".local/state/plangraph/oversight/inbox.plangraph-lock"),
        )
        .unwrap();
    lock.lock().unwrap();
    let output = fleet.fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("WAIT host-sync inbox: busy"), "{stderr}");
    assert!(!stderr.contains("FAIL host-sync inbox"), "{stderr}");
    assert_eq!(fleet.findings().len(), 1);
    assert!(!fleet.compiled());
}

/// A receiver downloads and verifies only the programs selected for its role.
#[test]
fn a_receiver_does_not_read_the_unselected_keeper_program() {
    let mut fleet = Fleet::new();
    fleet.build();
    fs::remove_file(fleet.set().join("pg-keeper-backup")).unwrap();
    let output = fleet.fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert!(!fleet.installed("pg-keeper-backup").exists());
    assert!(!fleet.compiled());
}
