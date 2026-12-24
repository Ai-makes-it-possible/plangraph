//! The close gate's required `host:unit` pairs and their receipt proofs.
#[path = "../../test_support/python.rs"]
mod test_python;

#[path = "keeper_deploy_pending/close.rs"]
mod close;

use serde_json::{json, Value};
use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

const MANIFEST: &str = include_str!("../../../deploy/manifest.toml");
const KEEPER: &str = "fixture-keeper";
const BUILD: &str = "fixture-build";
const WSL: &str = "fixture-wsl";

/// The units the blocked items waited for.
const WAITED: [&str; 15] = [
    "plangraph-review-probe.service",
    "pg-land-train-tick.service",
    "og-memory-copy.service",
    "og-memory-copy.timer",
    "pg-snapshot-pull.service",
    "pg-snapshot-pull-health.service",
    "plangraph-oversight-check.service",
    "plangraph-oversight-check.timer",
    "pg-feeder.service",
    "pg-oversight.service",
    "pg-oversight.timer",
    "pg-disk-hygiene.service",
    "pg-merge-close.service",
    "pg-wsl-cache-guard.service",
    "bin:pg-pilot-preflight",
];

struct Fixture {
    root: tempfile::TempDir,
    head: String,
}

fn git(repo: &Path, args: &[&str]) -> String {
    let output = pg_worker_core::git_test_support::command(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn host(id: &str, roles: Option<&str>) -> Value {
    let env = roles.map_or_else(|| json!({}), |roles| json!({"PG_HOST_ROLES": roles}));
    json!({
        "id": id, "aliases": [], "transport": "local", "os": "linux", "state_dir": "/fixture/state",
        "env": env,
        "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1, "mem_floor_mb": 1},
        "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1, "roles": ["orchestrate"],
        "repos": {"plangraph": {"root": "/fixture/repo", "worktrees_root": "/fixture/lanes",
            "remote": "origin", "import_roots": [], "cache_env": {}}}
    })
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        std::fs::create_dir_all(repo.join("deploy")).unwrap();
        std::fs::write(repo.join("deploy/manifest.toml"), MANIFEST).unwrap();
        for (package, cargo) in [
            ("plangraph-cli", include_str!("../Cargo.toml")),
            ("sample", "[package]\nname = \"pg-sample\"\n"),
            (
                "manual",
                "[package]\nname = \"manual\"\nautobins = false\n\
                 [[bin]]\nname = \"declared\"\npath = \"src/declared.rs\"\n\
                 [[bin]]\nname = \"dotted\"\npath = \"./src/main.rs\"\n",
            ),
            (
                "alpha",
                "[package]\nname = \"alpha\"\n\
                 [[bin]]\nname = \"alpha-agent\"\npath = \"src/bin/agent.rs\"\n",
            ),
            (
                "beta",
                "[package]\nname = \"beta\"\n\
                 [[bin]]\nname = \"beta-agent\"\npath = \"src/bin/agent.rs\"\n",
            ),
        ] {
            let directory = repo.join("rust").join(package);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("Cargo.toml"), cargo).unwrap();
        }
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "manifest"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let fixture = Self { root, head };
        fixture.registry(&[
            host(KEEPER, Some("keeper")),
            host(BUILD, Some("worker")),
            host(WSL, Some("wsl")),
        ]);
        fixture
    }

    fn registry(&self, hosts: &[Value]) {
        let registry = json!({"version": 1, "self": hosts[0]["id"], "hosts": hosts});
        std::fs::write(self.root.path().join("hosts.json"), registry.to_string()).unwrap();
    }

    fn request(&self, targets: &[&str]) -> Value {
        json!({
            "targets": targets, "named": [], "release": [], "parts": {}, "rows": [],
            "landings": ["landed"], "coverage": {}, "changes": [],
            "repo": self.root.path().join("repo"), "head": self.head, "own_repo": true,
        })
    }

    fn missing(&self, request: &Value) -> Vec<String> {
        let output = self.run(request);
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn run(&self, request: &Value) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["keeper-policy", "deploy-pending"])
            .env("HOME", self.root.path())
            .env("PG_LANDING_HOSTS", self.root.path().join("hosts.json"))
            .env_remove("PG_HOST_ROLES")
            .env_remove("XDG_CONFIG_HOME")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        write!(child.stdin.take().unwrap(), "{request}").unwrap();
        child.wait_with_output().unwrap()
    }
}

/// Deploy rows for these pairs.
fn prove(request: &mut Value, pairs: &[(&str, &str)]) {
    request["rows"] = pairs
        .iter()
        .map(|(host, unit)| json!({"host": host, "unit": unit}))
        .collect();
}

fn pairs(host: &str, units: &[&str]) -> Vec<String> {
    units.iter().map(|unit| format!("{host}:{unit}")).collect()
}

/// Health of a current unit whose process shows `run`.
fn facts(run: &str) -> Value {
    json!({"failed": false, "current": true, "run": run})
}

/// Every host's receipt holds the landing and reports each waited unit as `health`.
fn receipts(health: Value) -> Value {
    let units: serde_json::Map<String, Value> = WAITED
        .iter()
        .map(|unit| ((*unit).into(), health.clone()))
        .collect();
    let receipt = json!([["landed"], ["plangraph"], units]);
    json!({KEEPER: receipt, BUILD: receipt, WSL: receipt})
}

#[test]
fn each_unit_is_required_only_on_the_hosts_that_hold_its_role() {
    let fixture = Fixture::new();
    let mut expected = pairs(
        KEEPER,
        &[
            "og-memory-copy.service",
            "og-memory-copy.timer",
            "pg-disk-hygiene.service",
            "pg-feeder.service",
            "pg-merge-close.service",
            "pg-oversight.service",
            "pg-oversight.timer",
            "plangraph-oversight-check.service",
            "plangraph-oversight-check.timer",
            "plangraph-review-probe.service",
        ],
    );
    let everywhere = [
        "og-memory-copy.service",
        "og-memory-copy.timer",
        "pg-disk-hygiene.service",
        "pg-oversight.service",
        "pg-oversight.timer",
        "pg-snapshot-pull-health.service",
        "pg-snapshot-pull.service",
    ];
    expected.extend(pairs(BUILD, &everywhere));
    expected.extend(pairs(BUILD, &["pg-feeder.service"]));
    expected.extend(pairs(WSL, &everywhere));
    expected.extend(pairs(WSL, &["pg-wsl-cache-guard.service"]));
    expected.sort();
    assert_eq!(fixture.missing(&fixture.request(&WAITED)), expected);
}

#[test]
fn healthy_covering_receipts_leave_no_pair_of_the_waited_units() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&WAITED);
    request["coverage"] = receipts(facts("proven"));
    assert_eq!(fixture.missing(&request), Vec::<String>::new());
}

#[test]
fn a_failed_unit_holds_beside_a_deploy_row_and_every_other_fact_is_named() {
    let fixture = Fixture::new();
    let unit = "fixture-keeper:pg-merge-close.service";
    let mut request = fixture.request(&["pg-merge-close.service"]);
    request["coverage"] = receipts(facts("proven"));
    request["coverage"][KEEPER][0] = json!([]);
    assert_eq!(fixture.missing(&request), [unit]);
    prove(&mut request, &[(KEEPER, "pg-merge-close.service")]);
    assert_eq!(fixture.missing(&request), Vec::<String>::new());
    // Failed outweighs the row, also beside a definition that differs.
    request["coverage"] = receipts(json!({"failed": true, "current": false, "run": "proven"}));
    assert_eq!(fixture.missing(&request), [format!("{unit} (unit failed)")]);
    // An earlier release wrote only its one word; its failure still holds.
    request["coverage"] = receipts(json!({"state": "failed", "on": false}));
    assert_eq!(fixture.missing(&request), [format!("{unit} (unit failed)")]);
    prove(&mut request, &[]);
    for (health, note) in [
        (
            json!({"failed": false, "current": false, "run": "proven"}),
            "unit stale",
        ),
        (
            json!({"failed": false, "current": null, "run": "proven"}),
            "unit health unknown",
        ),
        (facts("old_process"), "old process"),
        (facts("pending"), "no successful run since install"),
    ] {
        request["coverage"] = receipts(health);
        assert_eq!(fixture.missing(&request), [format!("{unit} ({note})")]);
    }
}

#[test]
fn a_binary_is_proven_only_under_its_exact_name() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&["bin:pg-spawnd"]);
    request["coverage"] = receipts(facts("proven"));
    for host in [KEEPER, BUILD, WSL] {
        request["coverage"][host][1] = json!(["pg-spawnd"]);
    }
    assert_eq!(fixture.missing(&request), Vec::<String>::new());
    // Another binary of the same package is another program.
    request["coverage"][BUILD][1] = json!(["plangraph-spawn"]);
    assert_eq!(fixture.missing(&request), pairs(BUILD, &["bin:pg-spawnd"]));
}

#[test]
fn a_target_no_role_places_is_owed_by_the_release_roster() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&["bin:not-listed"]);
    let mut every = pairs(BUILD, &["bin:not-listed"]);
    every.extend(pairs(KEEPER, &["bin:not-listed"]));
    every.extend(pairs(WSL, &["bin:not-listed"]));
    assert_eq!(fixture.missing(&request), every);
    prove(
        &mut request,
        &[
            (KEEPER, "bin:not-listed"),
            (BUILD, "bin:not-listed"),
            (WSL, "bin:not-listed"),
        ],
    );
    assert_eq!(fixture.missing(&request), Vec::<String>::new());
}

#[test]
fn a_unit_the_manifest_of_main_does_not_name_needs_no_pair_in_its_own_repository() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&["gone.service"]);
    request["named"] = json!([KEEPER, BUILD, WSL]);
    assert_eq!(fixture.missing(&request), Vec::<String>::new());
    request["own_repo"] = json!(false);
    assert_eq!(fixture.missing(&request).len(), 3);
    request["own_repo"] = json!(true);
    request["repo"] = Value::Null;
    assert_eq!(fixture.missing(&request).len(), 3);
    request["targets"] = json!(["pg-land-train-tick.service"]);
    assert_eq!(fixture.missing(&request), Vec::<String>::new());
}

#[test]
fn a_repository_that_is_not_there_has_no_manifest_and_narrows_nothing() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&["gone.service", "bin:sample"]);
    request["changes"] = json!([["A", "rust/sample/src/main.rs"]]);
    request["named"] = json!([KEEPER]);
    request["repo"] = json!(fixture.root.path().join("absent"));
    assert_eq!(
        fixture.missing(&request),
        pairs(KEEPER, &["bin:sample", "gone.service"])
    );
}

#[test]
fn without_the_checkout_a_unit_can_be_proven_and_a_program_stays_owed() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&["gone.service", "bin:sample"]);
    request["changes"] = json!([["A", "rust/sample/src/main.rs"]]);
    request["named"] = json!([KEEPER]);
    request["repo"] = json!(fixture.root.path().join("absent"));
    // The package builds `pg-sample`, so a row under the folder's name is another program's.
    prove(
        &mut request,
        &[(KEEPER, "bin:sample"), (KEEPER, "gone.service")],
    );
    assert_eq!(
        fixture.missing(&request),
        [format!("{KEEPER}:bin:sample (program name unreadable)")]
    );
}

#[test]
fn a_repository_path_that_cannot_be_read_is_refused() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&["gone.service"]);
    // A path below a regular file fails with another error than a path that is not there.
    request["repo"] = json!(fixture.root.path().join("hosts.json/repo"));
    let output = fixture.run(&request);
    assert!(!output.status.success(), "{output:?}");
}

#[test]
fn a_host_with_unreadable_roles_keeps_its_pairs_and_is_named_so() {
    let fixture = Fixture::new();
    fixture.registry(&[host(KEEPER, Some("keeper")), host(BUILD, None)]);
    let mut request = fixture.request(&["pg-feeder.service"]);
    request["named"] = json!([KEEPER, BUILD]);
    assert_eq!(
        fixture.missing(&request),
        [
            "fixture-build:pg-feeder.service (roles unreadable)",
            "fixture-keeper:pg-feeder.service"
        ]
    );
}

#[test]
fn naming_only_hosts_without_the_role_does_not_clear_a_deployed_unit() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&["pg-merge-close.service"]);
    request["named"] = json!([BUILD]);
    assert_eq!(
        fixture.missing(&request),
        pairs(KEEPER, &["pg-merge-close.service"])
    );
    fixture.registry(&[host(BUILD, Some("worker"))]);
    assert_eq!(fixture.missing(&request), ["(hosts unnamed)"]);
}

#[test]
fn a_host_with_the_released_health_form_costs_only_its_own_unit_pairs() {
    let fixture = Fixture::new();
    let unit = "pg-disk-hygiene.service";
    let mut request = fixture.request(&[unit, "bin:plangraph"]);
    request["coverage"] = receipts(facts("proven"));
    request["coverage"][KEEPER][2][unit] = json!({"state": "ok", "on": true});
    assert_eq!(
        fixture.missing(&request),
        [format!("{KEEPER}:{unit} (unit health unknown)")]
    );
}

#[test]
fn an_entry_point_is_looked_up_under_the_name_its_package_gives_it() {
    let fixture = Fixture::new();
    for (package, program) in [("plangraph-cli", "plangraph"), ("sample", "pg-sample")] {
        let target = format!("bin:{package}");
        let mut request = fixture.request(&[&target]);
        request["changes"] = json!([["A", format!("rust/{package}/src/main.rs")]]);
        request["coverage"] = receipts(facts("proven"));
        for host in [KEEPER, BUILD, WSL] {
            request["coverage"][host][1] = json!([program]);
        }
        assert_eq!(fixture.missing(&request), Vec::<String>::new());
        request["coverage"][BUILD][1] = json!([package]);
        assert_eq!(
            fixture.missing(&request),
            [format!("{BUILD}:bin:{program}")]
        );
    }
    // A row for another program that happens to carry the folder's name proves nothing.
    let mut request = fixture.request(&["bin:sample"]);
    request["changes"] = json!([["A", "rust/sample/src/main.rs"]]);
    request["named"] = json!([KEEPER]);
    prove(&mut request, &[(KEEPER, "bin:sample")]);
    assert_eq!(fixture.missing(&request), pairs(KEEPER, &["bin:pg-sample"]));
    prove(&mut request, &[(KEEPER, "bin:pg-sample")]);
    assert_eq!(fixture.missing(&request), Vec::<String>::new());
    // With autobins off, an undeclared file is no program.
    let mut request = fixture.request(&["bin:ignored"]);
    request["changes"] = json!([["A", "rust/manual/src/bin/ignored.rs"]]);
    assert_eq!(fixture.missing(&request), Vec::<String>::new());
    // A declared path is the same file with or without its leading `./`.
    let mut request = fixture.request(&["bin:manual"]);
    request["changes"] = json!([["A", "rust/manual/src/main.rs"]]);
    request["named"] = json!([KEEPER]);
    assert_eq!(fixture.missing(&request), pairs(KEEPER, &["bin:dotted"]));
}

#[test]
fn a_parts_declared_host_holds_a_renamed_program_until_it_has_its_row() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&["bin:sample"]);
    request["changes"] = json!([["A", "rust/sample/src/main.rs"]]);
    request["parts"] = json!({"bin:sample": ["fixture-outside"]});
    let program = "bin:pg-sample";
    let mut rows = vec![(KEEPER, program), (BUILD, program), (WSL, program)];
    prove(&mut request, &rows);
    assert_eq!(
        fixture.missing(&request),
        pairs("fixture-outside", &[program])
    );
    rows.push(("fixture-outside", program));
    prove(&mut request, &rows);
    assert_eq!(fixture.missing(&request), Vec::<String>::new());
}

#[test]
fn two_packages_with_one_file_name_keep_their_own_part_hosts() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&["bin:agent"]);
    request["changes"] = json!([
        ["A", "rust/alpha/src/bin/agent.rs"],
        ["A", "rust/beta/src/bin/agent.rs"]
    ]);
    request["parts"] = json!({
        "rust/alpha/src/bin/agent.rs": ["fixture-outside"],
        "rust/beta/src/bin/agent.rs": [],
    });
    let roster = |unit| [BUILD, KEEPER, WSL].map(|host| format!("{host}:{unit}"));
    let mut expected = vec!["fixture-outside:bin:alpha-agent".to_owned()];
    expected.extend(roster("bin:beta-agent"));
    expected.sort();
    assert_eq!(fixture.missing(&request), expected);
    // A name both packages share ties the declared host to neither, so the roster counts too.
    request["parts"] = json!({"bin:agent": ["fixture-outside"]});
    let mut expected = Vec::new();
    for unit in ["bin:alpha-agent", "bin:beta-agent"] {
        expected.extend(roster(unit));
        expected.push(format!("fixture-outside:{unit}"));
    }
    expected.sort();
    assert_eq!(fixture.missing(&request), expected);
}

#[test]
fn a_file_that_builds_no_program_still_makes_its_name_shared() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&["bin:agent"]);
    // `manual` has autobins off and does not declare this file.
    request["changes"] = json!([
        ["A", "rust/alpha/src/bin/agent.rs"],
        ["A", "rust/manual/src/bin/agent.rs"]
    ]);
    request["parts"] = json!({"bin:agent": ["fixture-outside"]});
    prove(&mut request, &[("fixture-outside", "bin:alpha-agent")]);
    assert_eq!(
        fixture.missing(&request),
        [BUILD, KEEPER, WSL].map(|host| format!("{host}:bin:alpha-agent"))
    );
}
