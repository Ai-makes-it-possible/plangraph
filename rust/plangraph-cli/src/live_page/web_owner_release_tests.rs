use super::*;
use pg_worker_core::run::chain_record;
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    thread::{self, JoinHandle},
};

const OPT_IN: &str = crate::owner_web::settings::publication::ENABLED;
const TOKEN_FILE: &str = "PLANGRAPH_SETTINGS_TOKEN_FILE";

/// Serve the exact sequence of fixture requests expected from one publication.
fn keeper(site: &mut Fixture, replies: Vec<(&'static str, Value)>) -> JoinHandle<()> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    site.write("keeper-token", "fixture-token\n");
    site.env.insert(
        "PG_TOKEN_FILE".into(),
        site.path("keeper-token").display().to_string(),
    );
    site.env.insert(
        "PG_URL".into(),
        format!("http://{}", listener.local_addr().unwrap()),
    );
    listener.set_nonblocking(true).unwrap();
    thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        for (path, body) in replies {
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(peer) => break peer,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        assert!(std::time::Instant::now() < deadline, "missing {path}");
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let target = request.split_ascii_whitespace().nth(1).unwrap();
            assert_eq!(target.split('?').next(), Some(path), "{request}");
            for line in reader.lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            let body = body.to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    })
}

/// Use a cached interface so this publication test needs no build jail.
fn cached_interface(site: &Fixture) {
    site.seed();
    fs::remove_file(site.path("private/render-tree/ui/package-lock.json")).unwrap();
}

/// Progress is measured as part of the release and then cut down to each grant.
#[test]
fn release_projects_fresh_progress_and_its_failures_for_each_reader() {
    let mut site = Fixture::new();
    cached_interface(&site);
    site.write("readers.toml", "[readers]\nguest = [\"demo\"]\n");
    site.env.insert(
        "PLANGRAPH_WEB_READERS".into(),
        site.path("readers.toml").display().to_string(),
    );
    site.write(
        "groups.json",
        r#"{"schema":1,"projects":[{"project":"demo"},{"project":"tools"}]}"#,
    );
    let now = chrono::Utc::now().to_rfc3339();
    let plan = json!({"generated":now,"items":[{"project":"demo"},{"project":"tools"}]});
    site.write(
        "staged.html",
        &rendered("one").replace(&super::plan("one"), &plan.to_string()),
    );
    site.write("keeper-token", "fixture-token\n");
    site.env.insert(
        "PG_TOKEN_FILE".into(),
        site.path("keeper-token").display().to_string(),
    );
    site.env
        .insert("PG_URL".into(), "http://fixture.invalid".into());
    let ready = json!({"items":[{"project":"tools"}],"unknown":[{"project":"demo"}]}).to_string();
    pg_worker_core::executable_test_support::write_script(
        &site.path("bin"),
        "curl",
        &format!(
            "#!/bin/sh\nfor arg do\n  if [ \"$arg\" = 'http://fixture.invalid/v1/ready?fmt=json&all=1' ]; then\n    printf '%s\\n200\\napplication/json\\n%s' '{ready}' '{}'\n    exit 0\n  fi\ndone\nexit 1\n",
            ready.len(),
        ),
    );
    assert_eq!(
        publish(&site.cfg, &site.web(), &site.path("staged.html"), &|_| true),
        0
    );
    let read = |name: &str| serde_json::from_str::<Value>(&site.served(name).unwrap()).unwrap();
    assert_eq!(
        read("project-progress.json")["unread"],
        json!([
            {"project":"demo","source":"Keeper ready items"},
            {"project":"tools","source":"Git commits"}
        ])
    );
    let reader = read("readers/guest/project-progress.json");
    assert_eq!(
        reader["unread"],
        json!([{"project":"demo","source":"Keeper ready items"}])
    );
    assert_eq!(reader["sources"], json!(["Project progress sources"]));
    assert!(!reader.to_string().contains("tools"));
    assert!(!site.served("index.html").unwrap().contains("tools"));
}

#[path = "web_batches_access_tests.rs"]
mod batch_access;

/// An ungranted project's batch is published only in the owner data.
#[test]
fn release_keeps_batch_evidence_out_of_reader_data() {
    let mut site = Fixture::new();
    cached_interface(&site);
    site.write("scrub-words", "");
    site.cfg.repo = "Owner/Repo".into();
    site.env
        .insert(crate::live_page::web_batches::SETTING.into(), "on".into());
    site.write("readers.toml", "[readers]\nguest = [\"demo\"]\n");
    for (name, path) in [
        ("PLANGRAPH_WEB_READERS", "readers.toml"),
        ("PLANGRAPH_SPAWN_STATE", "spawn"),
    ] {
        site.env
            .insert(name.into(), site.path(path).display().to_string());
    }
    site.env
        .insert("PLANGRAPH_HOST".into(), "fixture-node".into());
    let now = chrono::Utc::now();
    let snapshot = json!({"generated":now, "items":[
        {"key":"demo:BUILD", "project":"demo"},
        {"key":"tools:BUILD", "project":"tools"}
    ]});
    site.write(
        "staged.html",
        &rendered("one").replace(&plan("one"), &snapshot.to_string()),
    );
    site.write(
        "spawn/runs/run-fixture/record.json",
        r#"{"run_id":"run-fixture","host":"fixture-node"}"#,
    );
    let receipt = json!({
        "schema":1, "batch_id":"pick-fixture", "writer_run_id":"run-fixture", "repository":"owner/repo",
        "items":[{"key":"tools:BUILD","revision":"r1"}], "time":now, "attempt":1, "state":"admitted",
        "claimant":"fixture-writer","epochs":{"tools:BUILD":1},"computer":"fixture-node",
        "branch":"refs/heads/lane/fixture","base_commit":"a".repeat(40)
    });
    chain_record::write::<chain_record::Admission>(
        &site.path("spawn"),
        &serde_json::from_value(receipt).unwrap(),
    )
    .unwrap();

    assert_eq!(
        publish(&site.cfg, &site.web(), &site.path("staged.html"), &|_| true),
        0
    );
    let owner = site.served("batches.json").unwrap();
    assert!(
        owner.contains("pick-fixture") && owner.contains("tools:BUILD"),
        "{owner}"
    );
    let reader = site.served("readers/guest/plan.json").unwrap();
    assert!(
        reader.contains("demo:BUILD") && !reader.contains("tools:BUILD"),
        "{reader}"
    );
    assert!(!reader.contains("pick-fixture"));
    assert!(site.served("readers/guest/batches.json").is_none());
}

/// Reader data and configuration alerts are available during legacy releases too.
#[test]
fn old_release_projects_reader_data_and_reports_a_bad_grant_file() {
    let mut site = Fixture::new();
    site.env.insert("PLANGRAPH_WEB_MAIN".into(), "old".into());
    site.env.insert(
        "PLANGRAPH_WEB_READERS".into(),
        site.path("readers.toml").display().to_string(),
    );
    site.write("readers.toml", "[readers]\nguest = [\"demo\"]\n");
    assert_eq!(site.publish("one"), 0);
    assert!(site.served("readers/guest/plan.json").is_some());
    site.write("readers.toml", "[readers");
    assert_eq!(site.publish("two"), 0);
    assert!(site.served("readers/guest/plan.json").is_none());
    assert!(site.alerts().iter().any(|line| line.contains("readers:")));
}

/// Export the catalogue with one visible row and one hidden row.
fn settings_release() -> Fixture {
    let site = Fixture::new();
    cached_interface(&site);
    site.write("scrub-words", "");
    site.write("token", "GH_TOKEN=fixture-forge-token\n");
    site.write(
        "private/render-tree/deploy/feeder/policy.toml",
        "batch_max_items = 6\nopen_pr_bound = 20\n",
    );
    site.write(
        "private/render-tree/configuration/settings-page.toml",
        r#"
schema = 1
[[source]]
file = "deploy/feeder/policy.toml"
format = "toml"
hosts = "all"
projects = "all"
setting = [
    { key = "batch_max_items", name = "Batch size", subject = "Limits" },
    { key = "open_pr_bound", name = "Open pull limit", subject = "Limits", hidden = true },
]
"#,
    );
    site
}

/// Read the state that was published in the switched release.
fn settings(site: &Fixture) -> Value {
    serde_json::from_str::<Value>(&site.served("settings.json").unwrap()).unwrap()
}

/// The release only reads proposals after opt-in and reports an unavailable Keeper.
#[test]
fn settings_release_gates_proposal_reads_and_reports_failure() {
    let mut site = settings_release();
    assert_eq!(site.publish("off"), 0);
    assert_eq!(
        settings(&site)["faults"],
        json!([
            "Settings publication is switched off. PLANGRAPH_WEB_SETTINGS_WRITE is not set to 1."
        ])
    );
    assert!(settings(&site).get("changes").is_none());
    assert!(settings(&site).get("changes_unreadable").is_none());
    assert!(!site
        .alerts()
        .iter()
        .any(|line| line.contains("settings.json:")));

    site.env.insert(OPT_IN.into(), "1".into());
    assert_eq!(site.publish("no-settings-token"), 0);
    assert_eq!(
        settings(&site)["faults"],
        json!(["Settings publication is switched off. PLANGRAPH_SETTINGS_TOKEN_FILE is not set."])
    );
    assert!(settings(&site).get("changes").is_none());
    assert!(settings(&site).get("changes_unreadable").is_none());
    assert!(!site.path("private/settings-forge.json").exists());

    add_settings_token(&mut site);
    assert_eq!(site.publish("unreadable"), 0);
    assert_eq!(settings(&site)["changes_unreadable"], true);
    assert!(site
        .alerts()
        .iter()
        .any(|line| line.contains("settings proposals could not be read")));
    site.env.insert(OPT_IN.into(), "0".into());
    assert_eq!(
        crate::live_page::run_command("publish-settings", &[], &site.env),
        1
    );
}

/// An opted-in publisher alarms when it cannot load a dedicated token.
#[test]
fn settings_release_alarms_for_unusable_dedicated_token() {
    for (file, contents, reason) in [
        (None, None, "PLANGRAPH_SETTINGS_TOKEN_FILE is not set"),
        (Some("missing"), None, "has no readable token"),
        (Some("private"), None, "has no readable token"),
        (Some("empty"), Some(""), "has no readable token"),
        (
            Some("settings-token"),
            Some("GH_TOKEN=fixture-forge-token\n"),
            "the settings token matches the check-reading token",
        ),
    ] {
        let mut site = settings_release();
        site.env.insert(OPT_IN.into(), "1".into());
        if let Some(file) = file {
            if let Some(contents) = contents {
                site.write(file, contents);
            }
            site.env
                .insert(TOKEN_FILE.into(), site.path(file).display().to_string());
        }
        assert_eq!(site.publish("unusable-settings-token"), 0, "{file:?}");
        let alerts = site.alerts();
        assert!(
            alerts.iter().any(|line| line.contains("settings.json:")
                && line.contains("settings proposals could not be read")
                && line.contains(reason)),
            "{file:?}: {alerts:?}"
        );
        assert!(!site.path("private/settings-forge.json").exists());
    }
}

/// Configure a forge credential dedicated to writing settings proposals.
fn add_settings_token(site: &mut Fixture) {
    site.write("settings-token", "GH_TOKEN=fixture-settings-token\n");
    site.env.insert(
        TOKEN_FILE.into(),
        site.path("settings-token").display().to_string(),
    );
}

/// Reconcile kept wishes and publish statuses only for visible, listed rows.
#[test]
fn settings_release_projects_only_visible_rows() {
    let mut site = settings_release();
    site.env.insert(OPT_IN.into(), "1".into());
    add_settings_token(&mut site);
    let wishes: Vec<_> = ["batch_max_items", "open_pr_bound", "landing_backlog_max"]
        .into_iter()
        .enumerate()
        .map(|(index, key)| {
            json!({
                "seq": index + 1, "trace_id": "owner-setting", "from": "owner-web",
                "posted_by": "owner-web", "to": "order-log", "delivery": "unconfirmed",
                "key": format!("deploy/feeder/policy.toml#{key}"),
                "body": {"v": 1, "kind": "setting", "login": "owner", "at": "test",
                    "source": "web", "before": 6, "value": u64::MAX, "replaces": 0}
            })
        })
        .collect();
    let stub = keeper(
        &mut site,
        vec![
            ("/v1/snapshot", json!({})),
            ("/v1/messages", json!({"rows": wishes})),
            ("/v1/ready", json!({"items": []})),
        ],
    );
    assert_eq!(site.publish("visible"), 0);
    stub.join().unwrap();
    let settings = settings(&site);
    assert!(settings.get("changes_unreadable").is_none());
    let changes = settings["changes"].as_object().unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(
        changes["deploy/feeder/policy.toml#batch_max_items"]["state"],
        "refused"
    );

    let stub = keeper(&mut site, vec![("/v1/messages", json!({"rows": []}))]);
    assert_eq!(
        crate::live_page::run_command("publish-settings", &[], &site.env),
        0
    );
    stub.join().unwrap();
}
