use super::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::{fs, path::PathBuf};

mod coverage;
mod private;

const LIST: &str = r#"
schema = 1
feeder_stale_seconds = 600

[[source]]
file = "deploy/feeder/policy.toml"
format = "toml"
hosts = "every computer with the feeder"
projects = "all"
setting = [
  { key = "max_writers.*", subject = "Places", name = "Writers on {1}", hosts = "{1}", running = { feeder = "/limits/configured_writer_cap", host = "{1}" } },
  { key = "quota_floor_percent", subject = "Limits", name = "Quota floor", running = { feeder = "/limits/provider_quota_floor_percent" } },
  { key = "batch_max_items", subject = "Limits", name = "Items in one batch" },
]

[[source]]
file = "deploy/systemd/pg-feeder.timer"
format = "unit"
hosts = "this computer"
projects = "all"
setting = [
  { key = "Timer.OnUnitActiveSec", subject = "Time spans", name = "Feeder tick", running = { systemd = "OnUnitActiveUSec", unit = "pg-feeder.timer" } },
  { key = "Timer.OnCalendar", subject = "Time spans", name = "Feeder calendar", running = { systemd = "OnCalendar", unit = "pg-feeder.timer" } },
  { key = "Unit.**", not_a_setting = "description" },
]

[[source]]
file = "deploy/systemd/render.env.example"
installed = ".config/plangraph/render.env"
format = "env"
hosts = "the publishing computer"
projects = "all"
setting = [
  { key = "PLANGRAPH_ALERT_GRACE_S", subject = "Time spans", name = "Page lag before an alert", default = "1800", running = { env = "PLANGRAPH_ALERT_GRACE_S" } },
]

[[source]]
file = "agents.json"
format = "agents"
hosts = "{1}"
projects = "all"
setting = [
  { key = "*.places", subject = "Places", name = "Writer places {1} gives now" },
  { key = "*.writer_model", subject = "Models", name = "Models writing on {1}" },
  { key = "*.reviewer_model", subject = "Models", name = "Models reviewing on {1}" },
]
"#;

pub(super) struct Fixture {
    root: tempfile::TempDir,
    env: BTreeMap<String, String>,
    pub agents: Option<Vec<u8>>,
    pub previous: Option<Vec<u8>>,
}

pub(super) fn now() -> chrono::DateTime<chrono::Utc> {
    "2030-01-02T12:00:00Z".parse().unwrap()
}

impl Fixture {
    pub fn new(list: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = |name: &str| root.path().join(name).display().to_string();
        let env = [("HOME", path("home")), ("PATH", path("bin"))]
            .map(|(name, value)| (name.to_owned(), value))
            .into();
        let fixture = Self {
            root,
            env,
            agents: None,
            previous: None,
        };
        fixture.tree("configuration/settings-page.toml", list);
        fixture.home(".config/plangraph/scrub-words.txt", "");
        fixture
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn write(&self, path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn tree(&self, name: &str, text: &str) {
        self.write(self.root.path().join("tree").join(name), text);
    }

    pub fn home(&self, name: &str, text: &str) {
        self.write(self.root.path().join("home").join(name), text);
    }

    pub fn set(&mut self, name: &str, value: &str) {
        self.env.insert(name.into(), value.into());
    }

    /// A service manager that answers `show` with the given lines, or not at all.
    pub fn systemd(&self, answer: Option<&str>) {
        let script = match answer {
            Some(lines) => format!(
                "#!/bin/sh\nprintf '%s\\n' '{}'\n",
                lines.replace('\n', "' '")
            ),
            None => "#!/bin/sh\nexit 1\n".into(),
        };
        let bin = self.root.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        pg_worker_core::executable_test_support::write_executable(bin.join("systemctl"), &script);
        pg_worker_core::executable_test_support::write_executable(
            bin.join("systemd-analyze"),
            "#!/bin/sh\ncase \"$2\" in '*:0/10') n='*-*-* *:00/10:00';; *) n=\"$2\";; esac\necho \"Normalized form: $n\"\n",
        );
    }

    pub fn feeder(&self, at: &str, host: &str, limits: Value) {
        let row = json!({"at":at,"host":host,"limits":limits});
        self.home(
            ".local/state/plangraph/feeder/events.jsonl",
            &format!(
                "{row}\n{}\n",
                json!({"at":"2030-01-02T11:59:59Z","host":host})
            ),
        );
    }

    pub fn document(&self) -> Value {
        let words = words(&self.env).expect("the fixture holds a word list");
        document(&Inputs {
            words: &words,
            tree: &self.root.path().join("tree"),
            env: &self.env,
            agents: self.agents.as_deref(),
            previous: self.previous.as_deref(),
            now: now(),
        })
        .expect("a tree with a list gives a document")
    }
}

pub(super) fn row<'a>(document: &'a Value, id: &str) -> &'a Value {
    document["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap_or_else(|| panic!("no setting {id} in {document:#}"))
}

const POLICY: &str = "# limits\nquota_floor_percent = 10.0\n\n[max_writers]\nalpha = 3\nbeta = 5\n";
const TIMER: &str = "[Unit]\nDescription=tick\n[Timer]\nOnUnitActiveSec=2min\nOnCalendar=*:0/10\n";

fn loaded(active: &str) -> String {
    format!("LoadState=loaded\nActiveState=active\nTimersMonotonic={{ OnUnitActiveUSec={active} ; next_elapse=0 }}\nTimersCalendar={{ OnCalendar=*-*-* *:00/10:00 ; next_elapse=x }}")
}

fn standard() -> Fixture {
    let fixture = Fixture::new(LIST);
    fixture.tree("deploy/feeder/policy.toml", POLICY);
    fixture.tree("deploy/systemd/pg-feeder.timer", TIMER);
    fixture.systemd(Some(&loaded("2min")));
    fixture
}

const POLICY_ID: &str = "deploy/feeder/policy.toml#";
const TIMER_ID: &str = "deploy/systemd/pg-feeder.timer#";

#[test]
fn a_setting_names_its_value_source_line_and_scope() {
    let document = standard().document();
    let writers = row(&document, &format!("{POLICY_ID}max_writers.beta"));
    assert_eq!(writers["name"], "Writers on beta");
    assert_eq!(writers["subject"], "Places");
    assert_eq!(writers["value"], "5");
    assert_eq!(writers["file"], "deploy/feeder/policy.toml");
    assert_eq!(writers["line"], 6);
    assert_eq!(writers["hosts"], "beta");
    assert_eq!(writers["projects"], "all");
    // A listed setting the file does not name shows the default of the code.
    let batch = row(&document, &format!("{POLICY_ID}batch_max_items"));
    assert_eq!(batch["value"], Value::Null);
    assert_eq!(batch["default"], "6");
    assert_eq!(batch["in_force"], "unknown");
    assert_eq!(batch["reason"], "no running service reports this value");
    assert_eq!(document["generated_at"], "2030-01-02T12:00:00Z");
}

#[test]
fn a_service_that_runs_with_another_value_than_its_file_is_marked() {
    let fixture = standard();
    fixture.feeder(
        "2030-01-02T11:58:00Z",
        "alpha",
        json!({"configured_writer_cap":2,"provider_quota_floor_percent":10}),
    );
    fixture.systemd(Some(&loaded("9min")));
    let document = fixture.document();
    let cap = row(&document, &format!("{POLICY_ID}max_writers.alpha"));
    assert_eq!(
        (
            cap["in_force"].as_str(),
            cap["value"].as_str(),
            cap["running"].as_str()
        ),
        (Some("no"), Some("3"), Some("2"))
    );
    assert_eq!(cap["answered_at"], "2030-01-02T11:58:00Z");
    // 10.0 in the file and 10 in the report are one number.
    assert_eq!(
        row(&document, &format!("{POLICY_ID}quota_floor_percent"))["in_force"],
        "yes"
    );
    // Another computer's feeder does not report here.
    let other = row(&document, &format!("{POLICY_ID}max_writers.beta"));
    assert_eq!(other["in_force"], "unknown");
    assert_eq!(other["running"], Value::Null);
    let tick = row(&document, &format!("{TIMER_ID}Timer.OnUnitActiveSec"));
    assert_eq!(
        (tick["in_force"].as_str(), tick["running"].as_str()),
        (Some("no"), Some("9min"))
    );
    // systemd writes a calendar in its own form.
    assert_eq!(
        row(&document, &format!("{TIMER_ID}Timer.OnCalendar"))["in_force"],
        "yes"
    );
}

#[test]
fn a_silent_service_is_unknown_with_the_age_of_its_last_answer() {
    let mut fixture = standard();
    fixture.feeder(
        "2030-01-02T09:00:00Z",
        "alpha",
        json!({"configured_writer_cap":3}),
    );
    fixture.previous = Some(fixture.document().to_string().into_bytes());
    fixture.systemd(None);
    let document = fixture.document();
    let cap = row(&document, &format!("{POLICY_ID}max_writers.alpha"));
    assert_eq!(cap["in_force"], "unknown");
    assert_eq!(
        cap["running"],
        Value::Null,
        "an old report is not the running value"
    );
    assert_eq!(cap["answered_at"], "2030-01-02T09:00:00Z");
    assert_eq!(
        cap["reason"],
        "the feeder last reported more than 10 minutes ago"
    );
    let tick = row(&document, &format!("{TIMER_ID}Timer.OnUnitActiveSec"));
    assert_eq!(tick["in_force"], "unknown");
    assert_eq!(tick["running"], Value::Null, "never the file's value");
    assert_eq!(tick["reason"], "the service manager did not answer");
    // It answered at the publication before.
    assert_eq!(tick["answered_at"], "2030-01-02T12:00:00Z");
}

#[test]
fn a_timer_that_is_not_active_is_unknown() {
    let fixture = standard();
    fixture.systemd(Some("LoadState=loaded\nActiveState=inactive\nTimersMonotonic={ OnUnitActiveUSec=2min ; next_elapse=0 }"));
    let tick = fixture.document();
    let tick = row(&tick, &format!("{TIMER_ID}Timer.OnUnitActiveSec"));
    assert_eq!(
        (tick["in_force"].as_str(), tick["reason"].as_str()),
        (Some("unknown"), Some("the timer is not active"))
    );
}

#[test]
fn the_publisher_reports_its_own_environment() {
    let mut fixture = standard();
    fixture.home(
        ".config/plangraph/render.env",
        "# c\nPLANGRAPH_ALERT_GRACE_S=600\n",
    );
    let id = "deploy/systemd/render.env.example#PLANGRAPH_ALERT_GRACE_S";
    let document = fixture.document();
    let grace = row(&document, id);
    assert_eq!(
        (grace["value"].as_str(), grace["running"].as_str()),
        (Some("600"), Some("1800"))
    );
    assert_eq!(grace["in_force"], "no");
    assert_eq!(grace["file"], "render.env");
    assert_eq!(grace["line"], 2);
    fixture.set("PLANGRAPH_ALERT_GRACE_S", "600");
    assert_eq!(row(&fixture.document(), id)["in_force"], "yes");
}

#[test]
fn the_agent_list_gives_places_and_models_per_computer() {
    let mut fixture = standard();
    fixture.agents = Some(json!({"hosts":[
        {"host":"alpha","readable":true,"stale":false,"collected_at":"2030-01-02T11:59:00Z",
         "last_contact_at":"2030-01-02T11:59:00Z",
         "resources":{"places":{"used":1,"allowed":4}},
         "agents":[{"role":"implement","model":"writer-a"},{"role":"writer","model":"writer-a"},{"role":"review","model":"reviewer-b"}]},
        {"host":"beta","readable":false,"stale":false,"collected_at":null,"last_contact_at":"2030-01-01T08:00:00Z","agents":[]}
    ]}).to_string().into_bytes());
    let document = fixture.document();
    let places = row(&document, "agents.json#alpha.places");
    assert_eq!(
        (places["running"].as_str(), places["in_force"].as_str()),
        (Some("4"), Some("yes"))
    );
    assert_eq!(places["answered_at"], "2030-01-02T11:59:00Z");
    assert_eq!(
        row(&document, "agents.json#alpha.writer_model")["running"],
        "writer-a"
    );
    assert_eq!(
        row(&document, "agents.json#alpha.reviewer_model")["running"],
        "reviewer-b"
    );
    let silent = row(&document, "agents.json#beta.places");
    assert_eq!(
        (silent["in_force"].as_str(), silent["running"].as_str()),
        (Some("unknown"), None)
    );
    assert_eq!(silent["answered_at"], "2030-01-01T08:00:00Z");
}

/// A missing process table leaves a model gap, while unavailable disk numbers do not.
#[test]
fn model_coverage_depends_on_the_process_table_and_not_the_disks() {
    let mut fixture = standard();
    let disk = json!({"source":"disks","reason":"unreadable"});
    let process = json!({"source":"processes","reason":"missing"});
    for (failed, in_force) in [(json!([disk]), "yes"), (json!([disk, process]), "unknown")] {
        fixture.agents = Some(
            json!({"hosts":[{"host":"alpha","readable":true,"collected_at":"2030-01-02T11:59:00Z",
                "failed_sources":failed,"agents":[]}]})
            .to_string()
            .into_bytes(),
        );
        let document = fixture.document();
        for kind in ["writer_model", "reviewer_model"] {
            let model = row(&document, &format!("agents.json#alpha.{kind}"));
            assert_eq!(model["in_force"], in_force, "{model}");
            if in_force == "unknown" {
                assert_eq!(
                    model["reason"],
                    "a part of the agent list could not be read"
                );
            } else {
                assert_eq!(model["running"], "none at work");
            }
        }
    }
}

#[test]
fn a_tree_without_the_list_publishes_no_settings() {
    let empty = tempfile::tempdir().unwrap();
    let env = BTreeMap::new();
    let list = empty.path().join("words");
    fs::write(&list, "").unwrap();
    let words = pg_worker_core::private_words::PrivateWords::read(&list).unwrap();
    let inputs = Inputs {
        words: &words,
        tree: empty.path(),
        env: &env,
        agents: None,
        previous: None,
        now: now(),
    };
    assert!(document(&inputs).is_none());
}

#[test]
fn a_listed_file_that_cannot_be_read_is_a_fault_and_not_an_empty_value() {
    let fixture = standard();
    fixture.tree("deploy/feeder/policy.toml", "not toml [");
    let document = fixture.document();
    assert_eq!(
        document["faults"],
        json!(["deploy/feeder/policy.toml: could not be read"])
    );
    assert!(document["settings"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["file"] != "deploy/feeder/policy.toml"));
}

#[test]
fn a_line_is_the_settings_own_also_where_the_id_comes_after_it() {
    let fixture = Fixture::new(
        r#"
schema = 1
[[source]]
file = "hosts.json"
installed = ".config/plangraph/hosts.json"
no_example = true
format = "json"
hosts = "every computer"
projects = "all"
setting = [
  { key = "hosts.*.writer_places", subject = "Places", name = "Writer places set for {1}" },
  { key = "hosts.*.id", not_a_setting = "names the row" },
]
"#,
    );
    fixture.home(
        ".config/plangraph/hosts.json",
        "{\"hosts\": [\n {\"writer_places\": 4,\n  \"id\": \"alpha\"},\n\
         {\"writer_places\": 4,\n  \"id\": \"beta\"}\n]}\n",
    );
    let document = fixture.document();
    for (host, line) in [("alpha", 2), ("beta", 4)] {
        let places = row(&document, &format!("hosts.json#hosts.{host}.writer_places"));
        assert_eq!(places["line"], line, "{places}");
    }
}

/// Admission and host-sync read the profile from the checkout that the registry's `self` names.
#[test]
fn the_host_profile_is_the_one_admission_reads() {
    let mut fixture = Fixture::new(include_str!("../../../../configuration/settings-page.toml"));
    let checkout = fixture.path("checkout");
    fixture.home(
        ".config/plangraph/hosts.json",
        &json!({"version":1,"self":"Former-Alpha","hosts":[{"id":"alpha",
            "aliases":["former-alpha"],"repos":{"plangraph":{"root":checkout}}}]})
        .to_string(),
    );
    fixture.write(
        checkout.join("configuration/hosts/alpha.toml"),
        "host = \"alpha\"\nwriter_places = 3\n[rust_build]\nmin_jobs = 2\n",
    );
    for (named, writer_places) in [(None, "3"), (Some("beta"), "8")] {
        if let Some(named) = named {
            // A run that names its computer takes that computer's profile.
            fixture.set("PLANGRAPH_HOST_NAME", named);
            fixture.write(
                checkout.join("configuration/hosts/beta.toml"),
                "host = \"beta\"\nwriter_places = 8\n",
            );
        }
        let document = fixture.document();
        let places = row(
            &document,
            "configuration/hosts/example-host.toml#writer_places",
        );
        assert_eq!(places["value"], writer_places, "{places}");
        assert_eq!(places["line"], 2);
        let host = named.unwrap_or("alpha");
        assert_eq!(places["file"], format!("configuration/hosts/{host}.toml"));
        assert_eq!(places["hosts"], host);
    }
}
