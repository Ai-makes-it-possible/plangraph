//! The router's close of an open decision-only item, against Keeper's own Store.
use super::super::{
    batch::{invoke, method},
    decision_sync::tests::{interpreter_in, store::Keeper, Decisions, LOG},
    MethodDef, Python, Raw, Result,
};
use serde_json::{json, Value};

static ORIGIN_ENV: MethodDef = method(c"test_record_decision_read", record_decision_read);
const PROOF: &str = "| D-7001 | 2026-12-23 | CLOSE demo:S Closes: demo:S — done | router |\n";

fn row(cell: &str) -> String {
    format!("| D-7001 | 2026-12-23 | {cell} | router |\n")
}

/// Call the API close route and return a refusal as its text.
fn close(
    py: &Python,
    keeper: &Keeper<'_>,
    who: &str,
    key: &str,
    decision: &str,
) -> std::result::Result<Value, String> {
    let principal = if who == "router" {
        keeper.router.owned()
    } else {
        let auth = py.module("plangraph.keeper.auth").unwrap();
        let conn = keeper.store.attr("conn").unwrap();
        let projects = py.json(&json!(["demo"])).unwrap();
        let token = auth
            .method(
                "add_principal",
                &[
                    &conn,
                    &py.text(who).unwrap(),
                    &py.text(who).unwrap(),
                    &projects,
                    &py.module("builtins").unwrap().attr("None").unwrap(),
                ],
            )
            .unwrap();
        auth.method("authenticate", &[&conn, &token]).unwrap()
    };
    let body = py
        .json(&json!({"key": key, "decision_ref": decision}))
        .unwrap();
    let need = py.module("operator").unwrap().attr("getitem").unwrap();
    let route = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .attr("ROLE_CHECKED_VERBS")
        .unwrap()
        .method("__getitem__", &[&py.text("close_on_decision").unwrap()])
        .unwrap();
    match route
        .call_preserving_error(&[&keeper.store, &principal, &body, &need], || Ok(()))
        .unwrap()
    {
        Some(reply) => Ok(reply.decode_json().unwrap()),
        None => Err(py.exception_summary().unwrap()),
    }
}

fn count(py: &Python, keeper: &Keeper<'_>, sql: &str) -> u64 {
    let conn = keeper.store.attr("conn").unwrap();
    conn.method("execute", &[&py.text(sql).unwrap()])
        .unwrap()
        .method("fetchone", &[])
        .unwrap()
        .method("__getitem__", &[&py.int(0).unwrap()])
        .unwrap()
        .decode_json()
        .unwrap()
}

/// What a close would leave behind: state changes, evidence rows and close events.
fn traces(py: &Python, keeper: &Keeper<'_>) -> u64 {
    count(py, keeper, "SELECT COUNT(*) FROM items WHERE state!='open'")
        + count(py, keeper, "SELECT COUNT(*) FROM evidence")
        + count(
            py,
            keeper,
            "SELECT COUNT(*) FROM events WHERE type IN ('claimed','closed_on_decision')",
        )
}

/// The wrapped batch route leaves unused Python values alone when forwarding a close.
#[test]
fn a_batch_close_ignores_infinite_values_in_unused_fields() {
    let Some(py) = interpreter_in(
        module_path!(),
        "a_batch_close_ignores_infinite_values_in_unused_fields",
    ) else {
        return;
    };
    let body = py
        .module("json")
        .unwrap()
        .method(
            "loads",
            &[&py.text(r#"{"unused":1e999,"ops":[{"op":"close_on_decision","key":"demo:S","unused":-1e999}]}"#).unwrap()],
        )
        .unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let reply = py.json(&json!({"applied": 1})).unwrap();
    let apply = mock.call(&[], &[("return_value", &reply)]).unwrap();
    let namespace = py.module("types").unwrap().attr("SimpleNamespace").unwrap();
    let store = namespace.call(&[], &[("apply_ops", &apply)]).unwrap();
    let principal = namespace
        .call(&[], &[("role", &py.text("router").unwrap())])
        .unwrap();
    py.bind_decision_sync().unwrap();
    let need = py.module("operator").unwrap().attr("getitem").unwrap();
    let route = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .attr("ROUTER_VERBS")
        .unwrap()
        .method("__getitem__", &[&py.text("apply_ops").unwrap()])
        .unwrap();
    let ops = body
        .method("__getitem__", &[&py.text("ops").unwrap()])
        .unwrap();
    for batch in [None, Some("md-sync")] {
        if let Some(batch) = batch {
            body.method(
                "__setitem__",
                &[&py.text("batch").unwrap(), &py.text(batch).unwrap()],
            )
            .unwrap();
        }
        let result = route
            .call(&[&store, &principal, &body, &need], &[])
            .unwrap();
        assert_eq!(
            result.decode_json::<Value>().unwrap(),
            json!({"applied": 1})
        );
        let sent = apply.attr("call_args").unwrap().attr("args").unwrap();
        assert_eq!(sent.tuple_at(1).unwrap().value, ops.value);
    }
}

#[test]
fn the_router_closes_a_declared_item_from_open_in_one_call() {
    let Some(py) = interpreter_in(
        module_path!(),
        "the_router_closes_a_declared_item_from_open_in_one_call",
    ) else {
        return;
    };
    let keeper = Keeper::new(&py, "unused");
    keeper.decisions.publish(LOG, PROOF, "main");
    let before = close(&py, &keeper, "router", "demo:S", "D-7001");
    assert!(
        before.is_err(),
        "the claimed route cannot close it: {before:?}"
    );
    py.bind_direct_decision_close(&keeper.store).unwrap();
    let reply = close(&py, &keeper, "router", "demo:S", "D-7001").unwrap();
    assert_eq!(reply["state"], "done", "{reply}");
    assert_eq!(reply["decision_ids"], json!(["D-7001"]));
    assert_eq!(keeper.item("demo:S")["state"], "done");
    assert_eq!(count(&py, &keeper, "SELECT COUNT(*) FROM evidence"), 1);
    let events = "SELECT COUNT(*) FROM events WHERE type='closed_on_decision'";
    assert_eq!(count(&py, &keeper, events), 1);
    let claims = "SELECT COUNT(*) FROM events WHERE type='claimed'";
    assert_eq!(count(&py, &keeper, claims), 0);
    let again = close(&py, &keeper, "router", "demo:S", "D-7001").unwrap_err();
    assert!(again.contains("is DONE"), "{again}");
    assert_eq!(count(&py, &keeper, events), 1);
}

/// Record the HTTP lock depth when the decisions reader prepares a Git call.
unsafe extern "C" fn record_decision_read(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |_, data, _| {
        let depth = data.tuple_at(0)?.method("depth", &[])?;
        data.tuple_at(1)?.method("append", &[&depth])?;
        Ok(Some(data.tuple_at(2)?.call(&[], &[])?))
    })
}

/// The HTTP handler answers questions in all active states with the origin read outside its lock.
#[test]
fn a_decision_answers_an_active_question() {
    let Some(py) = interpreter_in(module_path!(), "a_decision_answers_an_active_question") else {
        return;
    };
    let data = py.json(&json!({})).unwrap();
    let config = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(&[], &[("_data", &data)])
        .unwrap();
    super::super::decision_reads::install(&py, &config).unwrap();
    let api = py.module("plangraph.keeper.api").unwrap();
    let auth = api.attr("auth").unwrap();
    let authenticate = auth.attr("authenticate").unwrap();
    let class = api.attr("KeeperHandler").unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let timing = py.module("plangraph.keeper.timing").unwrap();
    let adapters = py.module("plangraph.keeper.evidence_decisions").unwrap();
    let origin_env = adapters.attr("_origin_git_env").unwrap();
    let namespace = py.module("types").unwrap().attr("SimpleNamespace").unwrap();
    for state in ["open", "claimed", "in_review"] {
        let keeper = Keeper::new(&py, "unused");
        let log = format!(
            "{}| D-7002 | 2026-12-23 | Closes: demo:Q — choose Yes | router |\n",
            row("Closes: demo:S")
        );
        keeper.decisions.publish(LOG, &log, "main");
        // Older records may already have a claim or be in review when answered.
        let sql = py
            .text(
                "UPDATE items SET state=?, note='no deploy needed: a question' WHERE key='demo:Q'",
            )
            .unwrap();
        keeper
            .store
            .attr("conn")
            .unwrap()
            .method(
                "execute",
                &[&sql, &py.arguments(&[&py.text(state).unwrap()]).unwrap()],
            )
            .unwrap();
        py.bind_direct_decision_close(&keeper.store).unwrap();
        auth.set(
            "authenticate",
            &mock.call(&[], &[("return_value", &keeper.router)]).unwrap(),
        )
        .unwrap();
        let lock = timing.method("KeeperLock", &[]).unwrap();
        let depths = py.module("builtins").unwrap().method("list", &[]).unwrap();
        let data = py.arguments(&[&lock, &depths, &origin_env]).unwrap();
        adapters
            .set(
                "_origin_git_env",
                &py.scoped_callable(&ORIGIN_ENV, &data).unwrap(),
            )
            .unwrap();
        let server = namespace
            .call(&[], &[("store", &keeper.store), ("lock", &lock)])
            .unwrap();
        let handler = class.method("__new__", &[&class]).unwrap();
        handler.set("server", &server).unwrap();
        handler
            .set("path", &py.text("/v1/close_on_decision").unwrap())
            .unwrap();
        for name in ["_token", "_snapshot", "_json"] {
            handler.set(name, &mock.call(&[], &[]).unwrap()).unwrap();
        }
        let request = |decision| -> Result<(u16, Value)> {
            let body = py.json(&json!({"key":"demo:Q","decision_ref":decision}))?;
            handler.set("_read_body", &mock.call(&[], &[("return_value", &body)])?)?;
            handler.method("_handle", &[&py.text("POST")?])?;
            handler
                .attr("_json")?
                .attr("call_args")?
                .attr("args")?
                .decode_json()
        };
        assert_eq!(request("D-7001").unwrap().1["error"], "evidence_unverified");
        let origin = keeper.decisions.clone_path().join("../origin.git");
        let offline = origin.with_extension("offline");
        std::fs::rename(&origin, &offline).unwrap();
        assert_eq!(request("D-7002").unwrap().1["error"], "evidence_unverified");
        std::fs::rename(&offline, &origin).unwrap();
        assert_eq!(keeper.item("demo:Q")["state"], state);
        let (status, reply) = request("D-7002").unwrap();
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["state"], "done");
        assert_eq!(reply["decision_id"], "D-7002");
        assert_eq!(keeper.item("demo:Q")["state"], "done");
        let events = "SELECT COUNT(*) FROM events WHERE type='answered' AND key='demo:Q'";
        assert_eq!(count(&py, &keeper, events), 1);
        assert_eq!(depths.decode_json::<Vec<u32>>().unwrap(), [0, 0, 0]);
        auth.set("authenticate", &authenticate).unwrap();
    }
}

/// Each missing piece is named, and a refused close leaves no evidence, event or state change.
#[test]
fn each_refusal_names_the_missing_piece_and_keeps_the_item_open() {
    let Some(py) = interpreter_in(
        module_path!(),
        "each_refusal_names_the_missing_piece_and_keeps_the_item_open",
    ) else {
        return;
    };
    let named = |key: &str| row(&format!("CLOSE {key} Closes: {key} — done"));
    for (log, who, key, decision, expect) in [
        (PROOF.to_owned(), "router", "demo:S", "D-7999", "missing"),
        (
            row("Closes: demo:S"),
            "router",
            "demo:S",
            "D-7001",
            "no exact CLOSE demo:S token",
        ),
        (
            row("CLOSE demo:S"),
            "router",
            "demo:S",
            "D-7001",
            "no `Closes: demo:S` token",
        ),
        (
            named("demo:K"),
            "router",
            "demo:S",
            "D-7001",
            "no `Closes: demo:S` token",
        ),
        (
            named("demo:R"),
            "router",
            "demo:R",
            "D-7001",
            "needs review_tier 'none'",
        ),
        (
            named("demo:K"),
            "router",
            "demo:K",
            "D-7001",
            "needs evidence_kinds",
        ),
        (
            named("demo:B"),
            "router",
            "demo:B",
            "D-7001",
            "unfinished dependencies",
        ),
        (
            named("demo:A"),
            "router",
            "demo:A",
            "D-7001",
            "live_evidence_missing",
        ),
        (
            PROOF.to_owned(),
            "router",
            "demo:S",
            "main:log",
            "decision_ref must be D-NNNN",
        ),
        (PROOF.to_owned(), "worker", "demo:S", "D-7001", "claim"),
    ] {
        let keeper = Keeper::new(&py, "unused");
        keeper.decisions.publish(LOG, &log, "main");
        py.bind_direct_decision_close(&keeper.store).unwrap();
        let why = close(&py, &keeper, who, key, decision).unwrap_err();
        assert!(why.contains(expect), "{expect}: {why}");
        assert_eq!(traces(&py, &keeper), 0, "{why}");
    }
}

/// An item claimed after the routing read is not closed without the claimed route's gates.
#[test]
fn an_item_that_left_open_before_the_second_read_stays_as_it_is() {
    let Some(py) = interpreter_in(
        module_path!(),
        "an_item_that_left_open_before_the_second_read_stays_as_it_is",
    ) else {
        return;
    };
    let keeper = Keeper::new(&py, "unused");
    keeper.decisions.publish(LOG, PROOF, "main");
    py.bind_direct_decision_close(&keeper.store).unwrap();
    let mut claimed = keeper.item("demo:S");
    claimed["state"] = json!("claimed");
    let read = py
        .module("unittest.mock")
        .unwrap()
        .attr("Mock")
        .unwrap()
        .call(&[], &[("return_value", &py.json(&claimed).unwrap())])
        .unwrap();
    keeper.store.set("_get_or_refuse", &read).unwrap();
    let why = close(&py, &keeper, "router", "demo:S", "D-7001").unwrap_err();
    assert!(why.contains("item row changed during close"), "{why}");
    assert_eq!(traces(&py, &keeper), 0, "{why}");
}

/// A row that only a branch holds, or a remote that cannot be read, gives no authority.
#[test]
fn only_a_readable_row_on_origin_main_closes() {
    let Some(py) = interpreter_in(module_path!(), "only_a_readable_row_on_origin_main_closes")
    else {
        return;
    };
    let keeper = Keeper::new(&py, "unused");
    let decisions: &Decisions = &keeper.decisions;
    decisions.publish(LOG, PROOF, "side");
    py.bind_direct_decision_close(&keeper.store).unwrap();
    let why = close(&py, &keeper, "router", "demo:S", "D-7001").unwrap_err();
    assert!(why.contains("missing"), "{why}");
    let remote = decisions.clone_path().join("../origin.git");
    std::fs::remove_dir_all(remote).unwrap();
    let why = close(&py, &keeper, "router", "demo:S", "D-7001").unwrap_err();
    assert!(why.contains("fetch failed"), "{why}");
    assert_eq!(traces(&py, &keeper), 0, "{why}");
}
