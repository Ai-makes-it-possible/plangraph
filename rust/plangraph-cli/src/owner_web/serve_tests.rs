//! Admission, deadlines and the proxy route contract.
use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};

/// A save that becomes due during the startup probe stays eligible on the next tick.
#[test]
fn first_delivery_tick_keeps_answers_due_during_the_probe_eligible() {
    use chrono::{DateTime, TimeDelta, Utc};
    use std::cell::Cell;

    let before = DateTime::<Utc>::UNIX_EPOCH;
    let due = before + TimeDelta::seconds(1);
    let clock = Cell::new(before);
    first_delivery_tick(
        || clock.get(),
        || clock.set(due),
        |since| {
            assert_eq!(clock.get(), due);
            assert!(since < due, "the first ledger would skip this answer");
        },
    );
}

/// Exercise admission even on a runner that cannot bind the service socket.
#[test]
fn missing_login_header_keeps_only_the_main_owner_writes() {
    let config: Config = toml::from_str(
        r#"
        owner_login = "owner"
        origin = "https://plan.example.invalid"
        socket = "/test.sock"
        proxy_uid = 1000
        keeper_url = "http://keeper.example.invalid"
        token_file = "/test.token"
        start_order = ["demo"]
        default_receiver = "desk"
        [readers]
        guest = ["demo"]
        "#,
    )
    .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(HOST, "plan.example.invalid".parse().unwrap());
    headers.insert(ORIGIN, "https://plan.example.invalid".parse().unwrap());
    headers.insert(CONTENT_TYPE, "application/json".parse().unwrap());
    for login in ["owner", "guest", "stranger"] {
        headers.insert("remote-user", login.parse().unwrap());
        for (path, action) in ROUTES {
            if method_of(action) != Method::POST {
                continue;
            }
            assert_eq!(
                admit(&config, &Method::POST, path, &headers).is_ok(),
                login == "owner" && !matches!(action, Action::Profile | Action::Setting),
                "{login} {path}"
            );
        }
    }
    headers.insert("remote-user", "owner".parse().unwrap());
    for (name, bad) in [
        ("host", "other.example.invalid"),
        ("origin", "https://other.example.invalid"),
        ("sec-fetch-site", "cross-site"),
        ("content-type", "text/plain"),
    ] {
        let mut invalid = headers.clone();
        invalid.insert(name, bad.parse().unwrap());
        assert!(admit(&config, &Method::POST, "/next/api/answer", &invalid).is_err());
    }
    for value in [b"".as_slice(), b"guest", b"\xff"] {
        headers.insert(
            LOGIN_HEADER,
            hyper::header::HeaderValue::from_bytes(value).unwrap(),
        );
        assert!(admit(&config, &Method::POST, "/next/api/answer", &headers).is_err());
    }
    headers.insert(LOGIN_HEADER, "owner".parse().unwrap());
    assert!(admit(&config, &Method::POST, "/next/api/answer", &headers).is_ok());
    assert!(admit(&config, &Method::POST, "/next/api/setting", &headers).is_ok());
    let mut reader = headers.clone();
    reader.insert("remote-user", "guest".parse().unwrap());
    reader.insert(LOGIN_HEADER, "guest".parse().unwrap());
    assert!(admit(&config, &Method::POST, "/next/api/setting", &reader).is_err());
    headers.append(LOGIN_HEADER, "owner".parse().unwrap());
    assert!(admit(&config, &Method::POST, "/next/api/answer", &headers).is_err());
}

#[test]
fn a_write_waits_for_the_worker_before_it_and_a_panic_frees_the_turn() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let writes = Arc::new(Mutex::new(()));
        let soon = || Instant::now() + Duration::from_millis(100);
        let later = || Instant::now() + Duration::from_secs(5);
        let (release, blocked) = std::sync::mpsc::channel::<()>();
        let first = in_turn(Some(writes.clone()), soon(), move || {
            let _ = blocked.recv_timeout(Duration::from_secs(5));
            store::refuse(200, "first")
        });
        assert_eq!(first.await.0, 504);
        // Its caller has the answer; the worker still has the turn.
        let ran = Arc::new(AtomicBool::new(false));
        let seen = ran.clone();
        let second = in_turn(Some(writes.clone()), soon(), move || {
            seen.store(true, Ordering::SeqCst);
            store::refuse(200, "second")
        });
        assert_eq!((second.await.0, ran.load(Ordering::SeqCst)), (504, false));
        release.send(()).unwrap();
        let dies = in_turn(Some(writes.clone()), later(), || panic!("a worker dies"));
        assert_eq!(dies.await.0, 504);
        let next = in_turn(Some(writes), later(), || store::refuse(200, "next"));
        assert_eq!(next.await.0, 200);
    });
}

/// The routes that one list of the proxy's README names: what stands between backquotes
/// after `from`, which the text has once, and before `to`. `None` when there is no such list,
/// or when more than commas and "and" stands between the routes.
fn listed(readme: &str, from: &str, to: &str) -> Option<Vec<String>> {
    let (_, after) = readme.split_once(from)?;
    if after.contains(from) {
        return None;
    }
    let (list, _) = after.split_once(to)?;
    let mut routes = Vec::new();
    for (nth, piece) in list.split('`').enumerate() {
        if nth % 2 == 1 {
            routes.push(piece.to_owned());
        } else if !matches!(piece.trim(), "" | "," | "and") {
            return None;
        }
    }
    routes.sort();
    Some(routes)
}

/// Where the list of the request to the proxy's owner starts and ends.
const ASKED: (&str, &str) = ("- Send exactly", "to the sidecar");
/// Where the list of routes held for the owner's approval starts and ends.
const HELD_BACK: (&str, &str) = ("- Do not forward yet:", "until its owner approves it.");
/// The same of the list of the live checks.
const CHECKED: (&str, &str) = (
    "Live checks after the step. The routes are",
    ". Each of the writes",
);

/// The forwarding request and approval hold partition the service routes. The live
/// checks cover every route.
#[test]
fn the_login_proxy_is_asked_for_and_checked_on_exactly_the_routes_of_the_service() {
    let readme = include_str!("../../../../deploy/keeper-proxy/README.md");
    let mut routes: Vec<String> = ROUTES
        .iter()
        .map(|(path, action)| format!("{} {path}", method_of(*action)))
        .collect();
    routes.sort();
    let settings = [format!("POST {}", super::super::settings::ROUTE)];
    let passes = |text: &str| {
        let (Some(mut asked), Some(held_back)) = (
            listed(text, ASKED.0, ASKED.1),
            listed(text, HELD_BACK.0, HELD_BACK.1),
        ) else {
            return false;
        };
        if held_back != settings || asked.iter().any(|route| held_back.contains(route)) {
            return false;
        }
        asked.extend(held_back);
        asked.sort();
        asked == routes && listed(text, CHECKED.0, CHECKED.1).as_ref() == Some(&routes)
    };
    assert!(passes(readme), "proxy route lists must match the service");
    let route = "`POST /next/api/undo`";
    for (from, to) in [ASKED, CHECKED] {
        let start = readme.find(from).unwrap();
        let (head, list) = readme.split_at(start);
        // Left out of the list and only mentioned after it, in the same part.
        let missing = list.replacen(&format!("{route}, "), "", 1);
        let elsewhere = missing.replacen(to, &format!("{to}. Also {route}"), 1);
        let elsewhere = format!("{head}{elsewhere}");
        // One more method on the list.
        let extra = list.replacen(route, &format!("{route}, `DELETE /next/api/undo`"), 1);
        let extra = format!("{head}{extra}");
        assert_eq!(
            (passes(&elsewhere), passes(&extra)),
            (false, false),
            "left out and named elsewhere, one method too many: after {from:?}"
        );
    }
    let missing_from_both = readme.replacen(&format!("{route}, "), "", 1);
    assert_eq!(
        listed(&missing_from_both, HELD_BACK.0, HELD_BACK.1).as_deref(),
        Some(settings.as_slice())
    );
    assert!(
        !passes(&missing_from_both),
        "a route is missing from both forwarding lists"
    );
}

#[test]
fn a_blocked_worker_ends_in_unknown() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (release, blocked) = std::sync::mpsc::channel::<()>();
    let reply = runtime.block_on(async {
        let work = tokio::task::spawn_blocking(move || {
            let _ = blocked.recv_timeout(Duration::from_secs(5));
            store::refuse(200, "late")
        });
        answer_by(Instant::now() + Duration::from_millis(50), work).await
    });
    drop(release);
    assert_eq!(
        (reply.0, reply.1),
        (504, json!({"saved": false, "unknown": true}))
    );
}
