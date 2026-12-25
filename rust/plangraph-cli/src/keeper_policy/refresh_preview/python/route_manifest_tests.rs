//! The route comparison reads what this Keeper serves: the Python tables, the native additions
//! and the answers of the real request handler.
use super::Python;
use crate::keeper_deploy::route_parity::{missing, parse, Routes, SOURCES};
use crate::keeper_policy::refresh_preview::daemon::test_support;
use serde_json::json;
use std::{collections::BTreeSet, path::Path, time::Duration};

fn sources() -> [String; 4] {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    SOURCES.map(|path| std::fs::read_to_string(root.join(path)).unwrap())
}

/// The tables the request handler reads.
fn served(py: &Python) -> Routes {
    let api = py.module("plangraph.keeper.api").unwrap();
    let builtins = py.module("builtins").unwrap();
    let read = |name: &str| -> BTreeSet<String> {
        let table = api.attr(name).unwrap();
        builtins
            .method("list", &[&table])
            .unwrap()
            .decode_json()
            .unwrap()
    };
    Routes {
        get: read("_READ_VERBS"),
        post: read("_WRITE_VERBS"),
    }
}

fn ask(port: u16, method: &str, path: &str) -> Result<(u16, String), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into();
    let url = format!("http://127.0.0.1:{port}/{path}");
    let sent = match method {
        "GET" => agent.get(url).call(),
        _ => agent.post(url).send_empty(),
    };
    let mut response = sent.map_err(|error| error.to_string())?;
    let body = response.body_mut().read_to_string();
    Ok((response.status().as_u16(), body.map_err(|e| e.to_string())?))
}

#[test]
fn a_served_keeper_has_the_routes_of_this_checkout_until_one_is_gone() {
    let Some(py) = test_support::interpreter_for(
        module_path!(),
        "a_served_keeper_has_the_routes_of_this_checkout_until_one_is_gone",
    ) else {
        return;
    };
    let [api_routes, api, inbox, native] = sources();
    let python_only = parse(&[
        api_routes.clone(),
        api.clone(),
        inbox.clone(),
        String::new(),
    ]);
    assert_eq!(python_only.unwrap(), served(&py));

    let store_class = py
        .module("plangraph.keeper.store")
        .unwrap()
        .attr("Store")
        .unwrap();
    py.bind_deployment().unwrap();
    super::feeder_backoff::install(&py).unwrap();
    super::review_return::install(&py).unwrap();
    py.bind_spec_gate(&store_class, &py.json(&json!({})).unwrap())
        .unwrap();
    let routes = parse(&[api_routes, api, inbox, native]).unwrap();
    assert_eq!(routes, served(&py), "native_routes.txt names each addition");

    let namespace = py.module("types").unwrap().attr("SimpleNamespace").unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let store = namespace.call(&[], &[("conn", &none)]).unwrap();
    let address = py
        .arguments(&[&py.text("127.0.0.1").unwrap(), &py.int(0).unwrap()])
        .unwrap();
    let server = py
        .module("plangraph.keeper.api")
        .unwrap()
        .attr("KeeperHTTPServer")
        .unwrap()
        .call(&[&address, &store, &namespace.call(&[], &[]).unwrap()], &[])
        .unwrap();
    let port: u16 = server
        .attr("server_address")
        .unwrap()
        .tuple_at(1)
        .unwrap()
        .decode_json()
        .unwrap();
    let target = server.attr("serve_forever").unwrap();
    let thread = py
        .module("threading")
        .unwrap()
        .attr("Thread")
        .unwrap()
        .call(&[], &[("target", &target)])
        .unwrap();
    thread.method("start", &[]).unwrap();
    // Without the interpreter lock here the server's threads can answer.
    let compare = || py.native(|| missing(&routes, &mut |m, p| ask(port, m, p)));
    assert_eq!(compare(), Ok(Vec::new()));
    let tables = py.module("plangraph.keeper.api_routes").unwrap();
    for (table, name) in [("READ_VERBS", "ready"), ("WRITE_VERBS", "spec_gate")] {
        let name = py.text(name).unwrap();
        tables
            .attr(table)
            .unwrap()
            .method("remove", &[&name])
            .unwrap();
    }
    let lacking = compare();
    server.method("shutdown", &[]).unwrap();
    server.method("server_close", &[]).unwrap();
    assert_eq!(
        lacking,
        Ok(vec!["GET /ready".to_owned(), "POST /spec_gate".to_owned()])
    );
}
