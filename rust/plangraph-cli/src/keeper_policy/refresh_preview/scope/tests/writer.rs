//! Exercise the installed native control through Keeper's authenticated write dispatcher.
use super::{Ledger, Python};
use serde_json::json;

pub(super) fn exercise_native_control(py: &Python) {
    let root = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let result = pg_worker_core::git_test_support::command(root.path())
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-qb", "main"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    let cursor_state = root.path().join("cursor.json");
    let namespace = py.dict().unwrap();
    for (name, value) in [
        ("root", py.text(root.path().to_str().unwrap()).unwrap()),
        ("base", py.text(&base).unwrap()),
        (
            "install_native",
            py.daemon_ready(
                &py.json(
                    &json!({"config":root.path().join("keeper.json"), "cursor_state":cursor_state}),
                )
                .unwrap(),
            )
            .unwrap(),
        ),
    ] {
        namespace
            .method("__setitem__", &[&py.text(name).unwrap(), &value])
            .unwrap();
    }
    let run = |source: &str| {
        py.module("builtins")
            .unwrap()
            .method("exec", &[&py.text(source).unwrap(), &namespace])
            .unwrap();
    };
    run(BOOTSTRAP);
    let saved = Ledger::read(&cursor_state).unwrap();
    assert_eq!(saved.repositories()["demo"].tip, base);
    assert_eq!(saved.repositories()["demo"].unresolved.len(), 1);
    git(&[
        "commit",
        "--allow-empty",
        "-qm",
        "new delivery\n\nPlan-Item: demo:NEW",
    ]);
    let tip = git(&["rev-parse", "HEAD"]);
    namespace
        .method(
            "__setitem__",
            &[&py.text("tip").unwrap(), &py.text(&tip).unwrap()],
        )
        .unwrap();
    run(APPLY);
    let saved = Ledger::read(&cursor_state).unwrap();
    assert_eq!(saved.repositories()["demo"].tip, tip);
    assert!(saved.repositories()["demo"].unresolved.is_empty());
    let snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.path().join("snapshot.json")).unwrap()).unwrap();
    assert_eq!(snapshot["closed"], json!(["demo:NEW", "demo:WAIT"]));
    run(FAILED_REFRESH);
}

pub(super) const BOOTSTRAP: &str = r#"
import json
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch
from plangraph.keeper import api, api_routes, evidence_git, snapshot_io, timing
from plangraph.keeper.errors import Refused

root = Path(root)
tip = base
closed, pages = set(), []
lock = timing.KeeperLock(log_timing=False)
adapter = evidence_git.GitAdapter({"demo": root})
def read_candidates():
    rows = {key: {"key": key, "kind": "lane", "project": "demo", "state": "open"}
            for key in ("demo:NEW", "demo:WAIT", "demo:UNRELATED") if key not in closed}
    return list((key, "demo") for key in rows), SimpleNamespace(
        _adapter=lambda _: adapter, _deploy_inputs=rows,
        _refresh_merged_default_ref=lambda *_: True)
def build(refresh, generation, start):
    assert not lock._is_owned() and timing._request_timer.get() is None
    refresh.state = "ready"
    refresh._bundle = {"_warmed": {"demo": {"target": tip, "commits": {}}}}
def row(key):
    return {"key": key, "kind": "lane", "project": "demo", "state": "open"} if key not in closed else None
def close(principal, *, apply, frozen, limit, after, require_seats):
    assert apply and frozen and limit == 25 and principal.role == "system"
    assert lock.depth() == 1 and timing._request_timer.get() is None
    pages.append(after)
    result = dict(closed=[], listed=[], deployment_pending=[], parts=[], would_close=[], next_after=None)
    if tip == base:
        result["listed"] = [{"key": "demo:WAIT", "reason": "merge_repo_unknown"}]
        return result
    candidates = store._auto_merge_candidates(None, after, limit)
    keys = [item["key"] for item in candidates]
    assert keys == (["demo:NEW", "demo:WAIT"] if after is None else ["demo:WAIT"]), keys
    key = keys[0]
    closed.add(key)
    result["closed"] = [{"key": key}]
    result["next_after"] = key if after is None else None
    return result
def require_role(principal, *roles):
    if principal.role not in roles:
        raise Refused("forbidden", "fixture principal cannot write")
def snapshot(_):
    assert not lock._is_owned() and timing._request_timer.get() is None
    return {"closed": sorted(closed)}
store = SimpleNamespace(_adapter=lambda _: adapter, _item=row, AUTO_STATES={"open"},
                        close_merged_auto=close, _require_role=require_role)
system = SimpleNamespace(role="system")
publication = snapshot_io.SnapshotPublication()
publication.validate_reader = Mock()
reader = SimpleNamespace(conn=object(), snapshot=snapshot, list_bus_hosts=lambda: [])
server = SimpleNamespace(store=store, system=system, lock=lock, read_path="configured",
    read_store=lambda **kwargs: nullcontext(reader), snapshot_writer=None,
    snapshot_publication=publication, config=SimpleNamespace(snapshot=root / "snapshot.json"))
server.merge_refresh = api_routes.MergeRefresh(server)
handler = SimpleNamespace(server=server)
install_native(server)
def request(action, principal=system):
    with timing.RequestTimer(lock, verb="close_merged_auto"):
        try:
            return api.KeeperHandler._write(handler, "close_merged_auto", {"refresh": action}, principal)
        finally:
            assert lock.depth() == 1 and timing._request_timer.get() is not None
assert request("status") == {"scan": "idle", "generation": 0}
try:
    request({"apply": True}, SimpleNamespace(role="worker"))
    assert False, "unauthorized control reached the writer"
except Refused as error:
    assert error.code == "forbidden", error
for action in ({"apply": True, "since": {"demo": base}}, {"apply": False, "unexpected": True}):
    try:
        request(action)
        assert False, "invalid control request succeeded"
    except RuntimeError:
        pass
assert pages == []
with patch.object(api_routes.MergeRefresh, "_build", build), patch("plangraph.fleet_snapshot.load_fleet", return_value=None):
    assert request({"apply": True, "full": True})["scan"] == "ready"
"#;

const APPLY: &str = r#"
with patch.object(api_routes.MergeRefresh, "_read_candidates", lambda _: read_candidates()), \
     patch.object(api_routes.MergeRefresh, "_build", build), \
     patch("plangraph.fleet_snapshot.load_fleet", return_value=None):
    report = request({"apply": True})
assert report["scan"] == "ready", report
assert report["closed"] == ["demo:NEW", "demo:WAIT"], report
assert pages == [None, None, "demo:NEW"], pages
assert not hasattr(store, "_auto_merge_candidates")
assert publication.validate_reader.call_count == 2
assert json.loads((root / "snapshot.json").read_text())["closed"] == report["closed"]
"#;

const FAILED_REFRESH: &str = r#"
from time import monotonic

refresh = server.merge_refresh
with patch.object(refresh, "_read_candidates",
                  side_effect=Refused("conflict", "candidate snapshot deadline elapsed")):
    refresh._build(refresh._generation, monotonic())
failure = request("status")
assert failure["scan"] == "failed", failure
assert failure["error"] == "conflict", failure
assert failure["reason"] == "candidate snapshot deadline elapsed", failure
assert failure["step"].startswith("Refused at "), failure

with patch.object(api_routes.MergeRefresh, "_read_candidates",
                  side_effect=Refused("conflict", "candidate snapshot deadline elapsed")):
    failure = request({"apply": True, "full": True})
assert failure["scan"] == "failed", failure
assert failure["reason"] == "candidate snapshot deadline elapsed", failure

# A later generation that runs out of time must report its own failure.
scan = SimpleNamespace(**{field: {} for field in refresh._FIELDS})
scan.warm_merge_scan = lambda _: None
refresh._generation += 1
with patch.object(refresh, "_read_candidates", return_value=([], scan)), \
     patch.object(refresh, "_read_release_coverage", return_value=("", {})), \
     patch.object(refresh, "SCAN_BUDGET_SECONDS", 0):
    refresh._build(refresh._generation, monotonic())
    failure = request("status")
assert failure["scan"] == "failed", failure
assert failure["error"] == "budget_exceeded", failure
assert failure["seconds"] == 0, failure
"#;
