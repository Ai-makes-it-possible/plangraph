use super::{agents::compare, http::age, *};
use serde_json::{json, Value};
use std::collections::BTreeMap;

mod http_fixture;

/// The documentation and executable inventory cover exactly the same connections.
#[test]
fn documented_connections_match() {
    let rows = table(CONNECTED).collect::<Vec<_>>();
    let ids: Vec<_> = rows.iter().map(|row| row[0]).collect();
    assert_eq!(ids, CHECKS.iter().map(|check| check.0).collect::<Vec<_>>());
    assert!(rows.iter().all(|row| row.len() == 3 && !row[2].is_empty()));
}

/// API routes must reject the method that the owner actually uses, without accepting a write.
#[test]
fn anonymous_api_requires_401() {
    for status in [200, 302, 403, 404, 405, 500] {
        assert!(refused(status).is_err(), "{status}");
    }
    assert!(refused(401).is_ok());
}

/// Old, missing and future timestamps fail closed.
#[test]
fn missing_or_stale_data_is_bad() {
    let now = 1_800_000_000;
    for stamp in [None, Some(now + 1), Some(now - DAY - 1)] {
        assert!(age(stamp, now, DAY).is_err(), "{stamp:?}");
    }
    assert_eq!(age(Some(now - 60), now, DAY), Ok(60));
}

/// Every documented data file needs a usable object and its own fresh timestamp.
#[test]
fn each_data_file_fails_when_missing_invalid_or_old() {
    assert!(CHECKS.contains(&("batches", "batches.json")));
    let now = 1_800_000_000;
    let stamp = |time| {
        chrono::DateTime::from_timestamp(time, 0)
            .unwrap()
            .to_rfc3339()
    };
    for &(_, path) in CHECKS.iter().filter(|(_, path)| path.ends_with(".json")) {
        let payload = |time: i64| {
            let value = match path {
                "plan.json" => json!({"keeper_read_at": stamp(time), "items": []}),
                "agents.json" => json!({"generated_at": stamp(time)}),
                "groups.json" => json!({"source_modified_at": time}),
                "pull-requests.json" => json!({"last_good_at": stamp(time), "error": null}),
                "settings.json" => json!({"generated_at": stamp(time)}),
                "kg-export.json" => json!({"generated": stamp(time)}),
                "resource-history.json" => json!({"last_observed_at": time}),
                "telemetry.json" => json!({"generated_at": time}),
                "batches.json" => json!({"schema": 1, "generated_at": time, "batches": []}),
                _ => panic!("missing data fixture for {path}"),
            };
            value.to_string().into_bytes()
        };
        let mut reply = reply(200, "application/json");
        reply.bytes = payload(now);
        assert!(http::data_reply(&reply, path, now).is_ok(), "{path}");
        reply.status = 404;
        assert!(
            http::data_reply(&reply, path, now).is_err(),
            "{path} missing"
        );
        reply.status = 200;
        let limit = if matches!(path, "plan.json" | "agents.json") {
            FLEET_AGE
        } else {
            DAY
        };
        reply.bytes = payload(now - limit - 1);
        assert!(http::data_reply(&reply, path, now).is_err(), "{path} old");
        reply.bytes = b"not JSON".to_vec();
        assert!(
            http::data_reply(&reply, path, now).is_err(),
            "{path} invalid"
        );
    }
    let mut malformed = reply(200, "application/json");
    malformed.bytes = json!({"schema": 1, "generated_at": now, "batches":[{}]})
        .to_string()
        .into_bytes();
    assert!(http::data_reply(&malformed, "batches.json", now).is_err());

    let mut disabled = reply(200, "application/json");
    disabled.bytes = br#"{"enabled":false}"#.to_vec();
    assert!(http::data_reply(&disabled, "kg-export.json", now).is_err());
    let mut pulls = reply(200, "application/json");
    pulls.bytes = json!({"generated_at": stamp(now), "last_good_at": stamp(now),
        "error": {"code": "offline"}})
    .to_string()
    .into_bytes();
    assert!(http::data_reply(&pulls, "pull-requests.json", now).is_err());
    pulls.bytes = json!({"generated_at": stamp(now), "last_good_at": stamp(now - DAY - 1),
        "error": null})
    .to_string()
    .into_bytes();
    assert!(http::data_reply(&pulls, "pull-requests.json", now).is_err());
}

/// The fleet difference names exact rows and never treats silence or stale data as empty.
#[test]
fn agents_comparison_reports_missing_extra_silent_and_old() {
    let now = 1_800_000_000;
    let stamp = |t| chrono::DateTime::from_timestamp(t, 0).unwrap().to_rfc3339();
    let inventory = |id: &str| {
        let hosts = ["fixture-a", "fixture-b", "fixture-c"].map(|host| {
            json!({"host": host, "readable": true, "collected_at": stamp(now), "stale": false,
                "failed_sources": [], "agents": [{"id": id, "state": "running", "item": "demo:RUN", "age_s": 60}]})
        });
        json!({"generated_at": stamp(now), "hosts": hosts})
    };
    let published = inventory("first");
    assert!(compare(&published, &published, now).is_ok());
    let other = inventory("second");
    let both = compare(&published, &other, now).unwrap_err();
    assert!(
        both.contains("fixture-b demo:RUN age=60s second only in spawner"),
        "{both}"
    );
    assert!(
        both.contains("fixture-c demo:RUN age=60s first only in publication"),
        "{both}"
    );
    let mut age_unknown = published.clone();
    age_unknown["hosts"][0]["agents"][0]["age_s"] = Value::Null;
    assert!(compare(&age_unknown, &published, now)
        .unwrap_err()
        .contains("fixture-a demo:RUN age=unknown"));
    let mut silent = other.clone();
    silent["hosts"][1]["readable"] = json!(false);
    assert!(compare(&published, &silent, now)
        .unwrap_err()
        .contains("fixture-b: spawner list unreadable"));
    let mut stale = published.clone();
    stale["generated_at"] = json!(stamp(now - 901));
    assert!(compare(&stale, &published, now)
        .unwrap_err()
        .contains("901s old"));
    let mut extra_host = published.clone();
    let mut row = published["hosts"][0].clone();
    row["host"] = json!("fixture-d");
    extra_host["hosts"].as_array_mut().unwrap().push(row);
    assert!(compare(&published, &extra_host, now)
        .unwrap_err()
        .contains("fixture-d: publication host absent"));
    let mut undecidable = age_unknown;
    undecidable["hosts"][0]["agents"][0]["state"] = json!("unknown");
    assert!(compare(&undecidable, &undecidable, now)
        .unwrap()
        .contains("1 paired rows with unknown liveness"));
    let mut snapshot = published.clone();
    snapshot["hosts"][0]["collected_at"] = json!(stamp(now - 120));
    let mut started = published.clone();
    started["hosts"][0]["agents"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"newer","state":"running","item":"demo:NEW","age_s":119}));
    assert!(compare(&snapshot, &started, now)
        .unwrap()
        .contains("1 started since publication"));
    started["hosts"][0]["agents"][1]["age_s"] = json!(120);
    assert!(compare(&snapshot, &started, now)
        .unwrap_err()
        .contains("newer only in spawner"));
}

/// Exercise the inventory command's argument contract, fallback and output comparison.
#[test]
fn fleet_collection_uses_the_installed_spawner_fallback() {
    use std::{io, os::unix::process::ExitStatusExt, path::Path, process::Output};
    let now = chrono::Utc::now().to_rfc3339();
    let published = json!({"generated_at":now,"hosts":[{
        "host":"fixture-a", "readable":true, "stale":false, "collected_at":now,
        "failed_sources":[], "agents":[]
    }]});
    let home = Path::new("fixture-home");
    let mut attempts = Vec::new();
    let result = agents::collect(&published, Some(home), |cmd| {
        assert!(cmd.get_args().eq(["agents-view", "--json"]));
        let program = Path::new(cmd.get_program());
        attempts.push(program.to_owned());
        if program == Path::new("pg-spawnd") {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(Output {
            status: std::process::ExitStatus::from_raw(0),
            stdout: published.to_string().into_bytes(),
            stderr: Vec::new(),
        })
    });
    assert_eq!(
        attempts,
        [
            Path::new("pg-spawnd").to_owned(),
            home.join(".local/bin/pg-spawnd")
        ]
    );
    assert!(result.unwrap().contains("across 1 hosts"));
}

/// An empty HOME gives the fleet collector no installation directory to try.
#[test]
fn fleet_collection_skips_home_fallback_when_home_is_empty() {
    use std::{io, path::Path};
    let error = agents::collect(&Value::Null, Some(Path::new("")), |cmd| {
        assert_eq!(cmd.get_program(), "pg-spawnd");
        Err(io::ErrorKind::NotFound.into())
    })
    .unwrap_err();
    assert_eq!(
        error,
        format!("spawner inventory unavailable: {}", io::ErrorKind::NotFound)
    );
}

/// Missing parity or a skipped connection blocks retirement.
#[test]
fn retirement_requires_all_views_and_connections() {
    let missing = "| Graph | # | missing | missing |";
    let ready = "| Graph | # | /next/#/graph | graph.spec.ts |";
    assert!(retirement(missing, true).is_err());
    assert!(retirement("| Graph | # | filters missing | graph.spec.ts |", true).is_err());
    assert!(retirement(ready, false).is_err());
    assert!(retirement("", true).is_err());
    assert!(retirement(ready, true).is_ok());
}

/// A proxy error and a SPA fallback cannot masquerade as a JSON or library response.
#[test]
fn http_representations_are_checked() {
    let mut reply = reply(200, "text/html");
    assert!(require(&reply, "text/html").is_ok());
    assert!(require(&reply, "application/json").is_err());
    assert!(require(&reply, "text/javascript").is_err());
    reply.status = 404;
    assert!(require(&reply, "text/html").is_err());
}

/// A revision prefix, a different revision and an absent marker all fail.
#[test]
fn build_revision_is_exact() {
    let html = br#"<meta name="plangraph-build" content="0123456789">"#;
    assert!(build_revision(html, "0123456789").is_ok());
    assert!(build_revision(html, "0123456788").is_err());
    assert!(build_revision(html, "012345678").is_err());
    assert!(build_revision(b"<html/>", "0123456789").is_err());
}

/// Exercise both allowed old addresses and reject the wrong redirect and fallback HTML.
#[test]
fn old_address_requires_a_page_or_exact_redirect() {
    let base = address("https://fixture.invalid/next/").unwrap();
    let mut reply = reply(200, "text/html");
    assert!(http::legacy(&base, "/", &reply).is_err());
    reply.bytes = b"<script>PlanUI</script>".to_vec();
    assert!(http::legacy(&base, "/", &reply).is_ok());
    reply.status = 302;
    reply.location = Some("/login/".into());
    assert!(http::legacy(&base, "/plan-cdn.html", &reply).is_err());
    reply.location = Some("/next/".into());
    assert!(http::legacy(&base, "/plan-cdn.html", &reply).is_ok());
    reply.location = Some("./".into());
    assert!(http::legacy(&base, "/plan-cdn.html", &reply).is_err());
    reply.location = Some("next/".into());
    assert!(http::legacy(&base, "/", &reply).is_ok());
}

/// Links can hold a new view fragment and must resolve to this exact site.
#[test]
fn project_links_point_to_the_deploy() {
    let base = address("https://fixture.invalid/next/").unwrap();
    let page = address("https://fixture.invalid/project/").unwrap();
    assert!(http::links_to(
        &base,
        &page,
        r#"<a href="../next/#/now">Plan</a>"#
    ));
    assert!(!http::links_to(
        &base,
        &page,
        r#"<a href="https://other.invalid/next/">Plan</a>"#
    ));
    assert!(!http::links_to(&base, &page, "<p>/next/</p>"));
    assert!(http::links_to(&base, &page, "<a href=/next/>Plan</a>"));
    assert!(!http::links_to(
        &base,
        &page,
        "<!-- <a href='/next/'>Plan</a> -->"
    ));
    assert!(!http::links_to(
        &base,
        &page,
        r#"<a title=" href='/next/'">Other</a>"#
    ));
}

/// Inventory every tab the old address codec accepts and require a real test for mapped views.
#[test]
fn old_view_inventory_covers_the_codec_and_names_existing_tests() {
    let codec = include_str!("../../../../../src/plangraph/web/page_store.js");
    let names = codec
        .lines()
        .find(|line| line.contains("var PAGE_NAMES ="))
        .unwrap();
    let names: Value =
        serde_json::from_str(names.split_once(" = ").unwrap().1.trim_end_matches(';')).unwrap();
    let rows: Vec<_> = table(VIEWS.split_once("<!-- old-view-inventory -->").unwrap().1).collect();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let rust_tests = regex::Regex::new(r"(?m)^#\[test\]\nfn ([a-z_][a-z_0-9]*)\(").unwrap();
    let test_names: BTreeSet<_> = rust_tests
        .captures_iter(include_str!("tests.rs"))
        .map(|found| found.get(1).unwrap().as_str())
        .collect();
    for name in names.as_array().unwrap() {
        let address = format!("#pg={}", name.as_str().unwrap());
        assert!(
            rows.iter().any(|row| row[1].contains(&address)),
            "{address}"
        );
    }
    let fields = regex::Regex::new(r#"p\.push\("([a-z]+)="#).unwrap();
    for field in fields.captures_iter(codec) {
        let address = format!("{}=", &field[1]);
        assert!(
            rows.iter().any(|row| row[1].contains(&address)),
            "{address}"
        );
    }
    for row in rows {
        assert_eq!(row.len(), 4, "{row:?}");
        assert!(row.iter().all(|value| !value.is_empty()), "{row:?}");
        if row[3] == "missing" {
            assert!(row[2].contains("missing"), "{row:?}");
        } else {
            for test in row[3].split(", ").map(|test| test.trim_matches('`')) {
                if test.ends_with(".spec.ts") {
                    assert!(root.join("ui/tests").join(test).is_file(), "{test}");
                } else if test.ends_with(".test.ts") {
                    assert!(root.join("ui/src/lib").join(test).is_file(), "{test}");
                } else {
                    assert!(
                        test.strip_prefix("connected::tests::")
                            .is_some_and(|name| test_names.contains(name)),
                        "{test}"
                    );
                }
            }
        }
    }
}

/// An invented HTTP reply without a body or age.
fn reply(status: u16, mime: &str) -> http::Reply {
    http::Reply {
        status,
        mime: mime.into(),
        location: None,
        bytes: Vec::new(),
    }
}

/// Every API route in the owner service is included in the anonymous audit.
#[test]
fn anonymous_inventory_covers_every_owner_endpoint() {
    let source = include_str!("../../owner_web/serve.rs");
    let routes = regex::Regex::new(r#"\("(/next/api/[^"]+)", Action::([A-Za-z]+)\)"#).unwrap();
    let actual: BTreeMap<_, _> = routes
        .captures_iter(source)
        .map(|m| {
            let method = match m.get(2).unwrap().as_str() {
                "State" | "History" => "GET",
                _ => "POST",
            };
            (m.get(1).unwrap().as_str().to_owned(), method)
        })
        .collect();
    let checked: BTreeMap<_, _> = CHECKS
        .iter()
        .filter(|(_, method)| matches!(*method, "GET" | "POST"))
        .map(|(id, method)| (format!("/next/api/{}", super::api_route(id)), *method))
        .collect();
    assert!(!actual.is_empty());
    assert_eq!(actual, checked);
}
