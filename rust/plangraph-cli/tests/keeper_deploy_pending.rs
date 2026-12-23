//! The close gate's required `host:unit` pairs, their receipt proofs and decision holds.
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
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
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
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
            "targets": targets, "named": [], "release": [], "parts": {}, "proven": [], "holds": [],
            "decisions": [{}, {}], "coverage": {},
            "repo": self.root.path().join("repo"), "head": self.head, "own_repo": true,
        })
    }

    fn missing(&self, request: &Value) -> Vec<String> {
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
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

fn pairs(host: &str, units: &[&str]) -> Vec<String> {
    units.iter().map(|unit| format!("{host}:{unit}")).collect()
}

/// Every host's receipt covers the landing and reports each waited unit in `state`.
fn receipts(state: &str, on: bool) -> Value {
    let units: serde_json::Map<String, Value> = WAITED
        .iter()
        .map(|unit| ((*unit).into(), json!({"state": state, "on": on})))
        .collect();
    let receipt = json!([true, ["plangraph"], units]);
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
    expected.extend(pairs(WSL, &everywhere));
    expected.extend(pairs(WSL, &["pg-wsl-cache-guard.service"]));
    expected.sort();
    assert_eq!(fixture.missing(&fixture.request(&WAITED)), expected);
}

#[test]
fn healthy_covering_receipts_leave_no_pair_of_the_waited_units() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&WAITED);
    request["coverage"] = receipts("ok", true);
    assert_eq!(fixture.missing(&request), Vec::<String>::new());
}

#[test]
fn a_receipt_must_cover_the_landing_and_a_failed_unit_holds_even_beside_a_deploy_row() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&["pg-feeder.service"]);
    request["coverage"] = receipts("ok", true);
    request["coverage"][KEEPER][0] = json!(false);
    assert_eq!(
        fixture.missing(&request),
        pairs(KEEPER, &["pg-feeder.service"])
    );
    request["coverage"] = receipts("failed", true);
    request["proven"] = json!([[KEEPER, "pg-feeder.service"]]);
    assert_eq!(
        fixture.missing(&request),
        ["fixture-keeper:pg-feeder.service (unit failed)"]
    );
    request["coverage"] = receipts("not_run", true);
    assert_eq!(fixture.missing(&request), Vec::<String>::new());
    request["proven"] = json!([]);
    assert_eq!(
        fixture.missing(&request),
        ["fixture-keeper:pg-feeder.service (no successful run since install)"]
    );
}

#[test]
fn a_binary_is_proven_by_the_covering_receipt_that_installed_it() {
    let fixture = Fixture::new();
    let mut request = fixture.request(&["bin:plangraph"]);
    request["coverage"] = receipts("ok", true);
    assert_eq!(fixture.missing(&request), Vec::<String>::new());
    request["coverage"][BUILD][1] = json!([]);
    assert_eq!(fixture.missing(&request), pairs(BUILD, &["bin:plangraph"]));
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
    let mut request = fixture.request(&["pg-feeder.service"]);
    request["named"] = json!([BUILD]);
    assert_eq!(
        fixture.missing(&request),
        pairs(KEEPER, &["pg-feeder.service"])
    );
    fixture.registry(&[host(BUILD, Some("worker"))]);
    assert_eq!(fixture.missing(&request), ["(hosts unnamed)"]);
}

#[test]
fn a_hold_needs_a_live_decision_that_names_the_unit_and_ends_when_the_unit_is_on() {
    let fixture = Fixture::new();
    let unit = "plangraph-review-probe.service";
    let mut request = fixture.request(&[unit]);
    request["coverage"] = receipts("inactive", false);
    let row = |text: &str| json!([format!("| D-7010 | plangraph | {text} | ROUTER |")]);
    request["holds"] = json!([{"host": KEEPER, "unit": unit, "hold": "D-7010"}]);
    request["decisions"] = json!([{"D-7010": row("keep plangraph-review-probe off.")}, {}]);
    assert_eq!(fixture.missing(&request), Vec::<String>::new());

    let held = |request: &Value, why: &str| {
        assert_eq!(
            fixture.missing(request),
            [format!(
                "{KEEPER}:{unit} (unit inactive; hold D-7010 {why})"
            )]
        );
    };
    request["decisions"] = json!([{"D-7010": row("keep plangraph-review-probe-2 off")}, {}]);
    held(&request, "does not name the unit");
    request["decisions"] = json!([{}, {}]);
    held(&request, "is not recorded");
    request["decisions"] = json!([{"D-7010": row(unit)}, {"D-7010": "D-7011"}]);
    held(&request, "is superseded by D-7011");
    request["decisions"] = json!([{"D-7010": row(unit)}, {}]);
    request["coverage"] = receipts("inactive", true);
    held(&request, "ended: the unit is on");
}

/// Drive the Keeper's own call: evidence rows, decisions log, release index and pinned scan.
#[test]
fn the_keeper_close_passes_rows_holds_and_landings_to_the_gate() {
    let fixture = Fixture::new();
    let decisions = fixture.root.path().join("decisions.md");
    std::fs::write(
        &decisions,
        "| D-7010 | plangraph | pg-feeder.service stays off | ROUTER |\n",
    )
    .unwrap();
    let script = r#"
import json, sys
from plangraph.keeper.evidence_decisions import DecisionsAdapter
from plangraph.keeper.store_close import CloseMixin

repo, head, decisions = sys.argv[1:]
landed, named = 'a' * 40, 'b' * 40

class Git:
    def repo_path(self, project):
        return repo

class Store(CloseMixin):
    ancestors = [landed]
    health = {}
    rows = []
    def _adapter(self, name):
        return Git() if name == 'git' else DecisionsAdapter(decisions)
    def _merge_project(self, item):
        return 'plangraph'
    def _frozen_release_coverage(self, item):
        receipt = ('r', self.ancestors, {'plangraph'}, self.health)
        return {'fixture-keeper': receipt, 'fixture-build': receipt}
    def _evidence(self, key):
        return self.rows

def deploy(verified, **ref):
    return {'kind': 'deploy', 'verified': verified, 'ref': ref}

item = {'key': 'plangraph:H', 'project': 'plangraph'}
unit = ['deploy/systemd/pg-feeder.service', 'deploy/systemd/plangraph-review-probe.service',
        'rust/plangraph-cli/src/bin/plangraph.rs']
token = (head, frozenset([landed]), {})
store = Store()
out = [store._deploy_pending(item, unit, token)]
store.rows = [deploy(False, host='fixture-keeper', unit='pg-feeder.service', hold='D-7010'),
              deploy(True, host='fixture-keeper', unit='plangraph-review-probe.service', is_active='inactive',
                     type='oneshot', result='success')]
out.append(store._deploy_pending(item, unit, token))
store.rows.append(deploy(True, host='fixture-keeper', unit='plangraph-review-probe.timer', is_active='active'))
out.append(store._deploy_pending(item, unit, token))
store.health = {'plangraph-review-probe.service': {'state': 'failed', 'on': True}}
out.append(store._deploy_pending(item, unit, token))
store.health = {}
store.__dict__['_named_landings'] = {('plangraph:H', head): named}
out.append(store._deploy_pending(item, unit, token))
print(json.dumps(out))
"#;
    let output = test_python::command()
        .args(["-c", script])
        .arg(fixture.root.path().join("repo"))
        .arg(&fixture.head)
        .arg(&decisions)
        .env("HOME", fixture.root.path())
        .env("PG_KEEPER_POLICY_BIN", env!("CARGO_BIN_EXE_plangraph"))
        .env("PG_LANDING_HOSTS", fixture.root.path().join("hosts.json"))
        .env_remove("PG_HOST_ROLES")
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let feeder = "fixture-keeper:pg-feeder.service";
    let probe = "fixture-keeper:plangraph-review-probe.service";
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!([
            [feeder, probe],
            [probe],
            [],
            [format!("{probe} (unit failed)")],
            // A named merge the release does not hold leaves the binary unproven.
            [
                "fixture-build:bin:plangraph",
                "fixture-keeper:bin:plangraph"
            ],
        ])
    );
}
