//! How full each computer is, read from the real command and held against admission.
#![cfg(target_os = "linux")]
use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const GIB: f64 = 1_073_741_824.0;
const OLD: &str = "2026-01-01T00:00:00Z";

/// Write one file below `home`, with its parent directories.
fn put(home: &Path, path: &str, text: impl ToString) {
    let path = home.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text.to_string()).unwrap();
}

/// A home whose registry names `name`, whose host profile is `profile` and which runs one
/// native writer.
fn computer(home: &Path, name: &str, profile: &str) -> Value {
    let registry = json!({"version":1,"self":name,"hosts":[{"id":name,"aliases":[],
        "caps":{"mem_floor_mb":1024},
        "repos":{"plangraph":{"root":home.join("checkout"),"worktrees_root":home.join("trees")}}}]});
    put(home, ".config/plangraph/hosts.json", &registry);
    put(
        home,
        &format!("checkout/configuration/hosts/{name}.toml"),
        format!("host = \"{name}\"\n{profile}"),
    );
    put(
        home,
        "state/runs/run-writer/record.json",
        json!({"run_id":"run-writer","run_kind":"native-codex","role":"implement",
            "status":"running"}),
    );
    put(home, "words.txt", "# none\n");
    registry
}

/// The built command in an environment that sees only `home`.
fn command(home: &Path, search: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    command
        .env_clear()
        .env("HOME", home)
        .env("HOSTNAME", "here")
        .env("PATH", search)
        .env("PLANGRAPH_SPAWN_STATE", home.join("state"))
        .env("PLANGRAPH_OVERFLOW_HOSTS", home.join("overflow.json"))
        .env("PLANGRAPH_SCRUB_WORDS", home.join("words.txt"));
    command
}

/// What `agents-view` prints with `args`.
fn view(home: &Path, search: &str, args: &[&str]) -> Value {
    let output = command(home, search)
        .arg("agents-view")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// One answer of the policy command that native writer admission asks.
fn admission(home: &Path, action: &str, request: Value) -> Value {
    let mut child = command(home, "")
        .args(["native-writer-policy", action])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{action}: {output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// The precision of the published numbers.
fn tenth(number: f64) -> f64 {
    (number * 10.0).round() / 10.0
}

/// The size of this computer's memory in MiB.
fn mem_total_mb() -> u64 {
    let text = fs::read_to_string("/proc/meminfo").unwrap();
    let line = text.lines().find(|l| l.starts_with("MemTotal:")).unwrap();
    line.split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u64>()
        .unwrap()
        / 1024
}

#[test]
fn a_host_reports_the_limits_that_admission_applies() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let registry = computer(
        path,
        "box-a",
        "writer_places = 1\ncpu_load_threshold = 0.5\n",
    );
    let data = view(path, "", &["--json", "--write", "--local"]);
    let resources = &data["hosts"][0]["resources"];

    // The places are what the questions of native writer admission answer.
    let profile = admission(
        path,
        "host-profile",
        json!({"registry":registry,"name":"box-a"}),
    );
    let machine = std::thread::available_parallelism().unwrap().get();
    let places = admission(
        path,
        "places",
        json!({"profile":profile,"cores":machine,"total_mb":mem_total_mb()}),
    );
    let capacity = admission(
        path,
        "capacity",
        json!({"profile":profile,"card":{},"places":places,"state":path.join("state")}),
    );
    assert_eq!(capacity, json!([1, 1]));
    assert_eq!(
        resources["places"],
        json!({"used":capacity[0],"allowed":capacity[1]})
    );

    // Each limit is below the size of the machine by the reserve that its gate keeps.
    let cores = resources["cores"]["total"].as_u64().unwrap();
    assert!(cores > 0);
    assert_eq!(resources["cores"]["allowed"], tenth(cores as f64 * 0.5));
    assert!(resources["cores"]["used"].as_f64().is_some());

    let total_mb = mem_total_mb();
    let memory = &resources["memory_gb"];
    assert_eq!(memory["total"], tenth(total_mb as f64 / 1024.0));
    assert_eq!(
        memory["allowed"],
        tenth(total_mb.saturating_sub(1024) as f64 / 1024.0)
    );
    assert!(memory["used"].as_f64().unwrap() > 0.0);

    let disk = pg_worker_core::disk_runtime::disk_space(path).unwrap();
    assert_eq!(
        resources["disk_gb"]["total"],
        tenth(disk.total as f64 / GIB)
    );
    assert_eq!(
        resources["disk_gb"]["allowed"],
        tenth(disk.total.saturating_sub(5 << 30) as f64 / GIB)
    );
    assert!(resources["disk_gb"]["used"].as_f64().is_some());

    let published = view(path, "", &["--publish"]);
    let host = &published["hosts"][0];
    assert_eq!(host["host_id"], "here");
    assert_eq!(host["last_contact_at"], data["generated_at"]);
    assert_eq!(host["last_contact_at"].as_str().unwrap().len(), 20);
    assert_eq!(host["resources"]["places"], resources["places"]);
    assert_eq!(host["resources"]["memory_gb"]["allowed"], memory["allowed"]);
}

#[test]
fn a_higher_floor_of_the_work_drive_is_the_disk_limit() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    computer(
        path,
        "box-a",
        &format!(
            "[[drives]]\npath = '{}'\nroles = ['worktree']\norder = 1\nmin_free_gb = 6\n",
            path.display()
        ),
    );
    let data = view(path, "", &["--json", "--local"]);
    let disk = pg_worker_core::disk_runtime::disk_space(path).unwrap();
    assert_eq!(
        data["hosts"][0]["resources"]["disk_gb"]["allowed"],
        tenth(disk.total.saturating_sub(6 << 30) as f64 / GIB)
    );
}

#[test]
fn an_unknown_number_is_null_and_never_zero() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    // No registry: no dispatcher cutoff and no memory floor is configured here.
    put(path, "words.txt", "# none\n");
    put(path, "state/runs", "not a directory");
    put(path, "state/sessions/one.json", json!({}));
    let resources = view(path, "", &["--json", "--local"])["hosts"][0]["resources"].clone();
    assert_eq!(resources["cores"]["allowed"], Value::Null);
    assert_eq!(resources["memory_gb"]["allowed"], Value::Null);
    assert_eq!(resources["places"]["used"], Value::Null);
    assert!(resources["memory_gb"]["total"].as_f64().unwrap() > 0.0);

    // A registry row without the plangraph checkout does not say which profile applies.
    put(
        path,
        ".config/plangraph/hosts.json",
        json!({"version":1,"self":"box-c","hosts":[{"id":"box-c","aliases":[]}]}),
    );
    let resources = view(path, "", &["--json", "--local"])["hosts"][0]["resources"].clone();
    assert_eq!(resources["places"]["allowed"], Value::Null);
    assert_eq!(resources["memory_gb"]["allowed"], Value::Null);
}

#[test]
fn a_silent_host_keeps_its_last_numbers_and_their_time() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    computer(path, "box-a", "");
    put(
        path,
        "overflow.json",
        json!({"hosts":{"far":{"ssh":"far.invalid","spawner_src":"/x"},
            "older":{"ssh":"older.invalid","spawner_src":"/x"}}}),
    );
    let resources = json!({"cores":{"used":1.5,"allowed":6.4,"total":8},
        "memory_gb":{"used":10.2,"allowed":25.0,"total":31.0},
        "disk_gb":{"used":100.0,"allowed":495.0,"total":500.0},
        "places":{"used":2,"allowed":null}});
    put(
        path,
        ".local/state/plangraph/agents-view.json",
        json!({"hosts":[
            {"host":"far","readable":true,"collected_at":OLD,"last_contact_at":OLD,
                "agents":[],"resources":resources},
            // Written before the file carried resources.
            {"host":"older","readable":true,"collected_at":OLD,
                "agents":[{"name":"remote-worker","state":"running"}]}]}),
    );
    // No ssh on the search path: neither host can answer.
    let data = view(path, "", &["--json", "--write"]);
    let published = view(path, "", &["--publish"]);
    for hosts in [&data["hosts"], &published["hosts"]] {
        let far = &hosts[1];
        assert_eq!(far["host_id"], "far", "{far}");
        assert_eq!(far["readable"], false, "{far}");
        assert_eq!(far["stale"], true, "{far}");
        assert_eq!(far["last_contact_at"], OLD, "{far}");
        assert_eq!(far["resources"], resources, "{far}");
        let older = &hosts[2];
        assert_eq!(older["last_contact_at"], OLD, "{older}");
        assert_eq!(older["agents"][0]["name"], "remote-worker", "{older}");
        assert_eq!(older["resources"]["places"]["used"], Value::Null, "{older}");
    }
}

#[test]
fn publication_keeps_only_the_numbers_of_the_resources() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    put(path, "words.txt", "# none\n");
    put(
        path,
        ".local/state/plangraph/agents-view.json",
        json!({"hosts":[{"host":"far","readable":true,"agents":[],
            "last_contact_at":"2026-01-01T00:00:00.5Z",
            "resources":{"cores":{"used":"/secret/path","allowed":-1,"total":8,"note":"x"},
                "places":7,"secret":"y"}}]}),
    );
    let host = view(path, "", &["--publish"])["hosts"][0].clone();
    let unknown = json!({"used":null,"allowed":null,"total":null});
    assert_eq!(host["last_contact_at"], Value::Null);
    assert_eq!(
        host["resources"],
        json!({"cores":{"used":null,"allowed":null,"total":8},"memory_gb":unknown,
            "disk_gb":unknown,"places":{"used":null,"allowed":null}})
    );
}

#[test]
fn the_numbers_of_another_host_come_from_that_host() {
    let near = tempfile::tempdir().unwrap();
    let far = tempfile::tempdir().unwrap();
    let path = near.path();
    computer(path, "box-a", "writer_places = 1\n");
    computer(far.path(), "far", "writer_places = 3\n");
    put(
        path,
        "overflow.json",
        json!({"hosts":{"far":{"ssh":"far.invalid","spawner_src":far.path(),
            "state_dir":far.path().join("state")}}}),
    );
    // The stand-in for ssh runs the remote command line here, in the other host's home.
    let bin = path.join("bin");
    fs::create_dir(&bin).unwrap();
    write_ready_script(
        &bin,
        "ssh",
        &format!(
            "#!/bin/sh\nfor last; do :; done\nHOME='{}' exec /bin/sh -c \"$last\"\n",
            far.path().display()
        ),
    );
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_pg-spawnd"), bin.join("pg-spawnd")).unwrap();
    let search = format!("{}:/usr/bin:/bin", bin.display());
    let data = view(path, &search, &["--json"]);
    let hosts = &data["hosts"];
    assert_eq!(hosts[0]["resources"]["places"]["allowed"], 1, "{data}");
    assert_eq!(
        hosts[1]["resources"]["places"],
        json!({"used":1,"allowed":3}),
        "{data}"
    );
    assert_eq!(hosts[1]["last_contact_at"], data["generated_at"], "{data}");

    // A host that answers but cannot read its agent sources has still answered.
    fs::remove_dir_all(far.path().join("state/runs")).unwrap();
    let data = view(path, &search, &["--json"]);
    let answered = &data["hosts"][1];
    assert_eq!(answered["readable"], false, "{data}");
    assert_eq!(
        answered["resources"]["places"],
        json!({"used":0,"allowed":3}),
        "{data}"
    );
    assert_eq!(answered["last_contact_at"], data["generated_at"], "{data}");
}
