use pyo3::prelude::*;
use pyo3::types::PyDict;
use serde_json::Value;
use sha2::{Digest, Sha256};

const GOLDEN: &str =
    include_str!("../../plangraph-cli/tests/fixtures/keeper_state/fold_golden.json");

/// A run payload is truth-tested again at the run-only replay boundary.
#[test]
fn run_replay_uses_python_payload_truth_at_each_boundary() {
    use pyo3::ffi::c_str;
    Python::attach(|py| {
        let module = PyModule::new(py, "_state").unwrap();
        super::register(&module).unwrap();
        let fixture = PyModule::from_code(
            py,
            c_str!(
                r#"
class Payload(dict):
    calls = 0
    def __bool__(self):
        self.calls += 1
        return self.calls == 1

def observe(fold):
    row = {'key': 'demo:A', 'type': 'run_recorded', 'payload': Payload(run_id='run')}
    assert fold([row])['demo:A']['run_ids'] == '[]'
"#
            ),
            c_str!("run_fixture"),
            c_str!("run_fixture"),
        )
        .unwrap();
        fixture
            .call_method1("observe", (module.getattr("fold").unwrap(),))
            .unwrap();
    });
}

/// Compare ordered dictionaries, cached JSON, diagnostics and Python exceptions to the oracle.
#[test]
fn keeper_fold_differential_corpus() {
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    let oracle = golden["oracle"].as_str().unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(oracle)),
        golden["sha256"].as_str().unwrap()
    );
    let oracle: Value = serde_json::from_str(oracle).unwrap();
    Python::attach(|py| {
        py.import("sys")
            .unwrap()
            .getattr("path")
            .unwrap()
            .call_method1(
                "insert",
                (0, concat!(env!("CARGO_MANIFEST_DIR"), "/../../src")),
            )
            .unwrap();
        let module = PyModule::new(py, "_state").unwrap();
        super::register(&module).unwrap();
        let json = py.import("json").unwrap();
        let kwargs = PyDict::new(py);
        kwargs.set_item("separators", (",", ":")).unwrap();
        for case in oracle["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let events = json
                .call_method1("loads", (case["events"].as_str().unwrap(),))
                .unwrap();
            let unknown = pyo3::types::PyList::empty(py);
            let outcome = module.call_method1("fold", (&events, &unknown));
            match outcome {
                Ok(items) => {
                    let actual = json
                        .getattr("dumps")
                        .unwrap()
                        .call((items,), Some(&kwargs))
                        .unwrap()
                        .extract::<String>()
                        .unwrap();
                    assert_eq!(Some(actual.as_str()), case["result"].as_str(), "{name}");
                }
                Err(error) => {
                    assert_eq!(
                        Some(error.get_type(py).name().unwrap().to_str().unwrap()),
                        case["error"][0].as_str(),
                        "{name}: {error}"
                    );
                    assert_eq!(
                        Some(error.value(py).str().unwrap().to_str().unwrap()),
                        case["error"][1].as_str(),
                        "{name}"
                    );
                }
            }
            let actual = json
                .getattr("dumps")
                .unwrap()
                .call((unknown,), Some(&kwargs))
                .unwrap()
                .extract::<String>()
                .unwrap();
            assert_eq!(actual, case["unknown"].as_str().unwrap(), "{name}");
        }
    });
}

/// Compare the Rust registry's exports and replay partition with the pinned Python contract.
#[test]
fn keeper_event_registry_matches_replay_and_exec_fence() {
    use crate::registry::{self, Replay};
    use pyo3::types::{PyFrozenSet, PyTuple};

    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    let oracle: Value = serde_json::from_str(golden["oracle"].as_str().unwrap()).unwrap();
    Python::attach(|py| {
        let module = PyModule::new(py, "_state").unwrap();
        super::register(&module).unwrap();
        let registry = module
            .getattr("EVENT_TYPES")
            .unwrap()
            .cast_into::<PyTuple>()
            .unwrap();
        let state = module
            .getattr("STATE_EVENT_TYPES")
            .unwrap()
            .cast_into::<PyFrozenSet>()
            .unwrap();
        let inert = module
            .getattr("INERT_EVENT_TYPES")
            .unwrap()
            .cast_into::<PyFrozenSet>()
            .unwrap();
        let expected = oracle["event_types"].as_array().unwrap();
        assert_eq!(expected.len(), registry.len());
        assert_eq!(
            oracle["state_event_types"].as_array().unwrap().len(),
            state.len()
        );
        for (i, (name, replay)) in registry::EVENTS.iter().enumerate() {
            let kind = registry.get_item(i).unwrap();
            assert_eq!(Some(*name), expected[i].as_str());
            assert!(kind.eq(*name).unwrap());
            assert_eq!(registry::classify(&kind).unwrap(), Some(*replay));
            assert_eq!(
                state.contains(&kind).unwrap(),
                oracle["state_event_types"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item.as_str() == Some(name))
            );
            assert_eq!(inert.contains(&kind).unwrap(), *replay == Replay::Inert);
            assert!(!(state.contains(&kind).unwrap() && inert.contains(&kind).unwrap()));
        }
    });
}

/// Check that cancellation wins before any SQL and that driver failures keep their identity.
#[test]
fn terminal_lock_uses_the_caller_connection_and_preserves_errors() {
    use pyo3::ffi::c_str;
    Python::attach(|py| {
        py.import("sys")
            .unwrap()
            .getattr("path")
            .unwrap()
            .call_method1(
                "insert",
                (0, concat!(env!("CARGO_MANIFEST_DIR"), "/../../src")),
            )
            .unwrap();
        let module = PyModule::new(py, "_state").unwrap();
        super::register(&module).unwrap();
        let fixture = PyModule::from_code(
            py,
            c_str!(
                r#"
from plangraph.keeper.errors import Refused

class Connection:
    def __init__(self, result):
        self.result = result
        self.calls = 0

    def execute(self, query, parameters):
        self.calls += 1
        assert parameters == ('demo:A',)
        assert all(kind in query for kind in ['review_passed', 'closed_on_decision', 'answered'])
        if isinstance(self.result, Exception):
            raise self.result
        return self

    def fetchone(self):
        return self.result

def observe(guard):
    driver_error = RuntimeError('uncommitted statement failed')
    for state, result, expected, calls in [
        ('cancelled', driver_error, 'demo:A is cancelled', 0),
        ('done', None, None, 1),
        ('open', (1,), 'demo:A is DONE', 1),
        ('open', driver_error, driver_error, 1),
    ]:
        conn = Connection(result)
        try:
            guard(conn, {'key': 'demo:A', 'state': state})
        except Refused as exc:
            assert (exc.code, exc.msg) == ('locked', expected)
        except RuntimeError as exc:
            assert exc is expected
        else:
            assert expected is None
        assert conn.calls == calls
"#
            ),
            c_str!("guard_fixture"),
            c_str!("guard_fixture"),
        )
        .unwrap();
        fixture
            .call_method1("observe", (module.getattr("assert_unlocked").unwrap(),))
            .unwrap();
    });
}
