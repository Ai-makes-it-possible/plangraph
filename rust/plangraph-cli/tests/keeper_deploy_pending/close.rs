//! The Keeper's own call into the gate.
use super::{test_python, Fixture};
use serde_json::{json, Value};

/// Drive the Keeper's own call: evidence rows, release index and pinned scan.
#[test]
fn the_keeper_close_passes_eligible_rows_and_landings_to_the_gate() {
    let fixture = Fixture::new();
    let script = r#"
import json, sys
from plangraph.keeper.errors import Refused
from plangraph.keeper.store_close import CloseMixin

repo, head, tip = sys.argv[1:]
landed, named = 'a' * 40, 'b' * 40

class Git:
    def repo_path(self, project):
        return repo

class Store(CloseMixin):
    ancestors = [landed]
    health = {}
    rows = []
    floor = None
    def _adapter(self, name):
        return Git()
    def _merge_project(self, item):
        return 'plangraph'
    def _landing_floor(self, item, shas=()):
        return 201 if shas else self.floor
    def _frozen_release_coverage(self, item):
        receipt = ('r', self.ancestors, {'plangraph'}, self.health)
        return {'fixture-keeper': receipt, 'fixture-build': receipt}
    def _evidence(self, key):
        return self.rows

def row(host, epoch=2, unit='pg-disk-hygiene.service'):
    ref = {'host': f'fixture-{host}', 'unit': unit, 'is_active': 'active'}
    return {'kind': 'deploy', 'verified': True, 'epoch': epoch, 'at': 200, 'ref': ref}

item = {'key': 'plangraph:H', 'project': 'plangraph', 'epoch': 2}
unit = ['deploy/systemd/pg-disk-hygiene.service']
token = (head, frozenset([landed]), {})
store = Store()
store.rows = [row('keeper'), row('build', epoch=1)]
out = [store._deploy_pending(item, unit, token)]
store.rows = [row('keeper'), row('build')]
out.append(store._deploy_pending(item, unit, token))
store.floor = 201
out.append(store._deploy_pending(item, unit, token))
# The floor an item carries is the one the live gate was asked with.
out.append(store._deploy_pending(dict(item, _live_floor=200), unit, token))
store.floor = None
store.health = {'pg-disk-hygiene.service': {'failed': True}}
out.append(store._deploy_pending(item, unit, token))
store.rows, store.health = [], {}
program = ['rust/plangraph-cli/src/bin/plangraph.rs']
out.append(store._deploy_pending(item, program, token))
store.__dict__['_named_landings'] = {('plangraph:H', head): named}
out.append(store._deploy_pending(item, program, token))
# An unrelated commit moved the default tip past both rows.
store.__dict__.pop('_named_landings')
store.rows = [row('keeper'), row('build')]
out.append(store._deploy_pending(item, unit, (tip, frozenset([landed]), {})))
# A head a GO named for this item and pin is one of its landings.
store.__dict__['_go_heads'] = {('plangraph:H', tip): {named}}
out.append(store._deploy_pending(dict(item, _close_head=tip), unit, (tip, frozenset([landed]), {})))
try:
    store._deploy_pending(item, unit, ('0' * 40, frozenset([landed]), {}))
except Refused as error:
    out.append(f'{error.code}: {error.msg}')
print(json.dumps(out))
"#;
    let repo = fixture.root.path().join("repo");
    let commit = pg_worker_core::git_test_support::command(&repo)
        .env("GIT_COMMITTER_DATE", "@300 +0000")
        .args(["commit", "-q", "--allow-empty", "-m", "unrelated"])
        .output()
        .unwrap();
    assert!(commit.status.success(), "{commit:?}");
    let tip = pg_worker_core::git_test_support::command(&repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let tip = String::from_utf8(tip.stdout).unwrap();
    let mut command = test_python::command();
    command
        .args(["-c", script])
        .arg(fixture.root.path().join("repo"))
        .arg(&fixture.head)
        .arg(tip.trim())
        .env("HOME", fixture.root.path())
        .env("PG_LANDING_HOSTS", fixture.root.path().join("hosts.json"))
        .env_remove("PG_HOST_ROLES")
        .env_remove("XDG_CONFIG_HOME");
    assert!(test_python::use_cargo_binary(&mut command, "plangraph"));
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let pairs = |unit: &str, note: &str| {
        ["fixture-build", "fixture-keeper"].map(|host| format!("{host}:{unit}{note}"))
    };
    let unit = "pg-disk-hygiene.service";
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!([
            [format!("fixture-build:{unit}")],
            [],
            pairs(unit, ""),
            [],
            pairs(unit, " (unit failed)"),
            [],
            // A named merge the release does not hold leaves the binary unproven.
            pairs("bin:plangraph", ""),
            [],
            pairs(unit, ""),
            "evidence_unverified: deploy_policy_failed: CalledProcessError",
        ])
    );
}
