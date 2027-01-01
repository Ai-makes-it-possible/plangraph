//! Read the route tables of this checkout and judge a running Keeper's answers.
use super::{missing, parse, Routes, SOURCES};
use std::collections::BTreeSet;

/// The files that `SOURCES` names, as this checkout holds them.
pub(crate) fn sources() -> [String; 4] {
    let files = [
        (
            "src/plangraph/keeper/api_routes.py",
            include_str!("../../../../src/plangraph/keeper/api_routes.py"),
        ),
        (
            "src/plangraph/keeper/api.py",
            include_str!("../../../../src/plangraph/keeper/api.py"),
        ),
        (
            "src/plangraph/inbox/routes.py",
            include_str!("../../../../src/plangraph/inbox/routes.py"),
        ),
        (
            "rust/plangraph-cli/src/keeper_deploy/native_routes.txt",
            include_str!("native_routes.txt"),
        ),
    ];
    assert_eq!(files.map(|(path, _)| path), SOURCES);
    files.map(|(_, text)| text.to_owned())
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// A Keeper that serves `running`, answering as its dispatcher does without a token.
fn keeper(running: Routes) -> impl FnMut(&str, &str) -> Result<(u16, String), String> {
    move |method, path| {
        if path == "v1/health" {
            return Ok((200, r#"{"status":"ok"}"#.into()));
        }
        let name = path.strip_prefix("v1/").unwrap();
        let (allowed, other) = match method {
            "GET" => (&running.get, &running.post),
            _ => (&running.post, &running.get),
        };
        let status = if allowed.contains(name) {
            401
        } else if other.contains(name) {
            405
        } else {
            404
        };
        Ok((status, format!("no route {method} /{name}")))
    }
}

#[test]
fn the_tables_of_this_checkout_are_read() {
    let routes = parse(&sources()).unwrap();
    for name in [
        "ready",
        "hosts",
        "questions",
        "messages",
        "apply_grants",
        "undeployed",
    ] {
        assert!(routes.get.contains(name), "{name}");
    }
    for name in [
        "close_merged",
        "ack_message",
        "ask_question",
        "phase_plan",
        "spec_gate",
    ] {
        assert!(routes.post.contains(name), "{name}");
    }
}

#[test]
fn a_statement_that_cannot_be_evaluated_is_an_error() {
    for extra in [
        "READ_VERBS -= {\"ready\"}",
        "WRITE_VERBS.update(EXTRA)",
        "READ_VERBS = READ_VERBS - HIDDEN",
        "    WRITE_VERBS.add(\"when_configured\")",
        "READ_VERBS.add(NAME)",
    ] {
        let mut changed = sources();
        changed[0] = format!("{}\n{extra}\n", changed[0]);
        assert!(parse(&changed).is_err(), "{extra}");
    }
    let mut empty = sources();
    empty[0] = String::new();
    assert!(parse(&empty).is_err());
}

#[test]
fn a_route_of_main_that_the_keeper_lacks_is_named_per_method() {
    let routes = Routes {
        get: set(&["ready", "attempts", "both"]),
        post: set(&["close_merged", "attempts", "both"]),
    };
    let all = Routes {
        get: routes.get.clone(),
        post: routes.post.clone(),
    };
    assert_eq!(missing(&routes, &mut keeper(all)).unwrap(), [""; 0]);
    let older = Routes {
        get: set(&["attempts"]),
        post: set(&["ready"]),
    };
    assert_eq!(
        missing(&routes, &mut keeper(older)).unwrap(),
        [
            "POST /attempts",
            "GET /both",
            "POST /both",
            "POST /close_merged",
            "GET /ready"
        ]
        .map(str::to_owned)
        .into_iter()
        .collect::<Vec<_>>()
    );
}

/// An unreachable or odd Keeper is never read as serving its routes.
#[test]
fn an_answer_that_settles_nothing_is_an_error() {
    let routes = Routes {
        get: set(&["ready"]),
        post: set(&["claim"]),
    };
    for (health, route) in [(503, 405), (200, 500), (200, 200), (200, 404)] {
        let mut ask = |_: &str, path: &str| {
            Ok(if path == "v1/health" {
                (health, r#"{"status":"ok"}"#.to_owned())
            } else {
                (route, "unknown path".to_owned())
            })
        };
        assert!(missing(&routes, &mut ask).is_err(), "{health} {route}");
    }
    let mut down = |_: &str, _: &str| Err("refused".to_owned());
    assert!(missing(&routes, &mut down).is_err());
}

/// An annotated table is read, never skipped; so is an annotation the parser cannot evaluate.
#[test]
fn an_annotated_table_is_read_or_refused() {
    let mut files = sources();
    files[2].push_str("\nWRITE_VERBS: set[str] = {\"annotated_only\"}\n");
    assert!(parse(&files).unwrap().post.contains("annotated_only"));
    for statement in [
        "    WRITE_VERBS: set = {\"hidden\"}",
        "WRITE_VERBS: set[str]",
    ] {
        let mut files = sources();
        files[1].push_str(&format!("\n{statement}\n"));
        assert!(parse(&files).is_err(), "{statement}");
    }
}

/// An inbox without write routes is a table that was not read.
#[test]
fn an_empty_route_table_is_an_error() {
    for keep in ["READ_VERBS", "WRITE_VERBS"] {
        let mut files = sources();
        files[2] = format!("{keep} = {{\"one\"}}\n");
        assert_eq!(
            parse(&files),
            Err("a route table of main is empty".into()),
            "{keep}"
        );
    }
}

/// The unit serves the Keeper from the main checkout, which follows the default branch.
#[test]
fn the_keeper_unit_runs_from_the_main_checkout() {
    let unit = include_str!("../../../../deploy/systemd/plangraph-keeper.service");
    let line = |key: &str| {
        unit.lines()
            .find_map(|line| line.strip_prefix(key))
            .unwrap_or_else(|| panic!("the unit has no {key}"))
    };
    assert_eq!(line("WorkingDirectory="), "%h/code/plangraph");
    assert_eq!(line("Environment=PYTHONPATH="), "%h/code/plangraph/src");
}
