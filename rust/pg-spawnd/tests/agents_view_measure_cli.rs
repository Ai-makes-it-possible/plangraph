//! What measuring a computer may cost and change, and when its numbers are dated and marked.
#![cfg(target_os = "linux")]
mod agents_view_support;
use agents_view_support::*;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Put a pipe without a writer at `path`: opening it blocks like a hung file system.
fn hang(path: &std::path::Path) {
    fs::remove_file(path).unwrap();
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: the name is a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
}

/// The failed sources of `host` that are sections of the measurement, each with its reason.
fn cut_off(host: &Value) -> Vec<(&str, &str)> {
    let sections = ["cores", "memory", "disk", "places"];
    let mut found: Vec<_> = host["failed_sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["source"].as_str().unwrap(), f["reason"].as_str().unwrap()))
        .filter(|(source, _)| sections.contains(source))
        .collect();
    found.sort_unstable();
    found
}

#[test]
fn a_hung_file_system_costs_no_agent_rows() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    computer(path, "box-a", "");
    hang(&path.join("checkout/configuration/hosts/box-a.toml"));

    let data = view(path, "", &["--json", "--local"]);
    let host = &data["hosts"][0];
    assert_eq!(host["readable"], true, "{data}");
    assert_eq!(host["agents"].as_array().unwrap().len(), 1, "{data}");
    let unknown = json!({"used":null,"allowed":null,"total":null});
    let resources = &host["resources"];
    // The load and the CPUs were read before the profile that hangs: they stay.
    assert_eq!(resources["cores"]["allowed"], Value::Null, "{data}");
    assert!(resources["cores"]["total"].as_u64().unwrap() > 0, "{data}");
    assert!(resources["cores"]["used"].is_number(), "{data}");
    assert_eq!(resources["disk_gb"], unknown, "{data}");
    assert_eq!(resources["places"], json!({"used":null,"allowed":null}));
    // What was cut off is named, and only that: in the answer, the file and the publication.
    let late = ["cores", "disk", "places"].map(|source| (source, "timeout"));
    assert_eq!(cut_off(host), late, "{data}");
    let written = view(path, "", &["--json", "--write", "--local"]);
    assert_eq!(cut_off(&written["hosts"][0]), late, "{written}");
    let published = view(path, "", &["--publish"]);
    assert_eq!(cut_off(&published["hosts"][0]), late, "{published}");
    // What did not hang is measured.
    assert!(resources["memory_gb"]["total"].as_f64().unwrap() > 0.0);
    // The answer arrived when the time limit of the measurement ended.
    let waited = seconds(&host["last_contact_at"]) - seconds(&data["generated_at"]);
    assert!((2..=20).contains(&waited), "{data}");
}

#[test]
fn an_answer_is_dated_when_it_arrives() {
    let near = tempfile::tempdir().unwrap();
    let far = tempfile::tempdir().unwrap();
    computer(near.path(), "box-a", "");
    computer(far.path(), "far", "");
    let search = ssh_to(near.path(), far.path(), "sleep 2");
    let data = view(near.path(), &search, &["--json", "--write"]);
    let host = &data["hosts"][1];
    assert_eq!(host["readable"], true, "{data}");
    let waited = seconds(&host["last_contact_at"]) - seconds(&data["generated_at"]);
    assert!(waited >= 2, "{data}");
    let published = view(near.path(), &search, &["--publish"]);
    assert_eq!(
        published["hosts"][1]["last_contact_at"],
        host["last_contact_at"]
    );
}

#[test]
fn places_are_unknown_without_a_registry_row_and_trusted_checkout() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let places =
        || view(path, "", &["--json", "--local"])["hosts"][0]["resources"]["places"].clone();
    let unknown = json!({"used":null,"allowed":null});
    put(path, "words.txt", "# none\n");
    // No state folder: nothing says how many writers run here.
    assert_eq!(places(), unknown);
    // A state folder without a runs folder: admission counts a missing runs folder as zero
    // there, and so does the inventory. The limit stays unknown without a registry.
    put(path, "state/sessions/one.json", json!({}));
    assert_eq!(places(), json!({"used":0,"allowed":null}));
    // A registry that does not name this computer, and a row without a checkout.
    for registry in [
        json!({"version":1,"self":"box-c","hosts":[{"id":"box-d","aliases":[]}]}),
        json!({"version":1,"self":"box-c","hosts":[{"id":"box-c","aliases":[]}]}),
    ] {
        put(path, ".config/plangraph/hosts.json", &registry);
        assert_eq!(places()["allowed"], Value::Null, "{registry}");
    }
    // A number that merely cannot be looked up names no source.
    let host = view(path, "", &["--json", "--local"])["hosts"][0].clone();
    assert!(cut_off(&host).is_empty(), "{host}");
}

#[test]
fn counting_the_places_finishes_no_run() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    computer(path, "box-a", "writer_places = 3\n");
    let mut gone = Command::new("true").spawn().unwrap();
    let pid = gone.id();
    gone.wait().unwrap();
    let record = "state/runs/run-orphan/record.json";
    put(
        path,
        record,
        json!({"run_id":"run-orphan","run_kind":"native-codex","role":"implement",
            "status":"running","started":1.0,"supervisor_pid":pid}),
    );
    let before = fs::read(path.join(record)).unwrap();
    let data = view(path, "", &["--json", "--local"]);
    // The abandoned run holds no place, as for admission, and stays as it was.
    assert_eq!(
        data["hosts"][0]["resources"]["places"],
        json!({"used":1,"allowed":3}),
        "{data}"
    );
    assert_eq!(fs::read(path.join(record)).unwrap(), before);
}

#[test]
fn the_stale_mark_follows_the_rows_and_leaves_the_numbers() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    put(path, "words.txt", "# none\n");
    let old = "2026-01-01T00:00:00Z";
    let resources = json!({"cores":{"used":1.5,"allowed":6.4,"total":8},
        "memory_gb":{"used":10.2,"allowed":25.0,"total":31.0},
        "disk_gb":{"used":100.0,"allowed":495.0,"total":500.0},
        "places":{"used":2,"allowed":4}});
    put(
        path,
        ".local/state/plangraph/agents-view.json",
        json!({"hosts":[
            // It answered once and has never given rows.
            {"host":"far","readable":false,"reason":"source_unreadable","agents":[],
                "last_contact_at":old,"resources":resources}]}),
    );
    let host = view(path, "", &["--publish"])["hosts"][0].clone();
    assert_eq!(host["stale"], false, "{host}");
    assert_eq!(host["last_contact_at"], old, "{host}");
    assert_eq!(host["resources"], resources, "{host}");
    let schema: Value = serde_json::from_str(include_str!(
        "../../../src/plangraph/web/agents_schema.json"
    ))
    .unwrap();
    let described = schema["description"].as_str().unwrap_or_default();
    assert!(described.contains("last_contact_at"), "{described}");
}

/// Whether the process `pid` still runs; an ended one that no parent has reaped does not.
fn running(pid: &str) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit(')')
            .next()
            .is_some_and(|tail| !tail.trim_start().starts_with('Z'))
    })
}

#[test]
fn no_process_of_the_measurement_survives_it() {
    // The program only hangs; it stops the measuring process, so that nothing there can end it
    // in time; or the measuring process is gone before the program is.
    let endings = ["", "kill -STOP $PPID", "kill -KILL $PPID"];
    for (name, then) in ["mountpoint", "systemctl"]
        .iter()
        .flat_map(|name| endings.map(|then| (*name, then)))
    {
        let home = tempfile::tempdir().unwrap();
        let path = home.path();
        computer(path, "box-a", "");
        let drive = drive(path, "drive");
        let search = mounted(path, &[&drive]);
        hanging(path, name, then);
        let mut run = command(path, &search);
        run.args(["agents-view", "--json", "--local"]);
        if name == "mountpoint" {
            run.env("PLANGRAPH_WORKTREE_MOUNTS", &drive);
        }
        let data = printed(run);
        // Looked for at once: nothing may still be ending when the program has ended.
        let pids = fs::read_to_string(path.join("pids")).unwrap();
        let survivors: Vec<_> = pids.lines().filter(|pid| running(pid)).collect();
        assert!(survivors.is_empty(), "{name} {then}: {survivors:?}");
        assert_eq!(pids.lines().count(), 2, "{name} {then}: {pids}");
        // The section whose program was ended at its limit is named.
        if name == "mountpoint" && then.is_empty() {
            assert_eq!(cut_off(&data["hosts"][0]), [("disk", "timeout")], "{data}");
        }
        assert_eq!(data["hosts"][0]["readable"], true, "{data}");
    }
}

#[test]
fn the_collection_does_not_wait_for_the_measurement() {
    let near = tempfile::tempdir().unwrap();
    let far = tempfile::tempdir().unwrap();
    computer(near.path(), "box-a", "");
    computer(far.path(), "far", "");
    let drive = drive(near.path(), "drive");
    mounted(near.path(), &[&drive]);
    // The mount check of this computer and the ssh call each leave a mark and then wait for the
    // mark of the other: one that comes only after the other has ended is never seen.
    let mark = |name: &str| near.path().join(name);
    let search = ssh_to(
        near.path(),
        far.path(),
        &await_mark(&mark("measuring-started"), &mark("ssh-saw-measurement")),
    );
    program(
        near.path(),
        "mountpoint",
        &format!(
            ": > '{}'\n{}",
            mark("measuring-started").display(),
            await_mark(&mark("ssh-started"), &mark("measurement-saw-ssh"))
        ),
    );
    let mut run = command(near.path(), &search);
    run.args(["agents-view", "--json"])
        .env("PLANGRAPH_WORKTREE_MOUNTS", &drive);
    let data = printed(run);
    assert_eq!(data["hosts"][1]["readable"], true, "{data}");
    for seen in ["ssh-saw-measurement", "measurement-saw-ssh"] {
        assert!(mark(seen).exists(), "{seen}: {data}");
    }
}

#[test]
fn a_measurement_takes_at_most_a_quarter_of_the_time_of_the_caller() {
    let near = tempfile::tempdir().unwrap();
    let far = tempfile::tempdir().unwrap();
    let near_drive = drive(near.path(), "drive");
    let far_drive = drive(far.path(), "drive");
    computer(near.path(), "box-a", "");
    computer(
        far.path(),
        "far",
        &format!(
            "[[drives]]\npath = '{}'\nroles = ['worktree']\norder = 1\nmin_free_gb = 1\n",
            far_drive.display()
        ),
    );
    mounted(near.path(), &[&near_drive, &far_drive]);
    let search = ssh_to(near.path(), far.path(), "");
    // A mount check that needs 1.5 of the caller's 6 seconds: a quarter leaves a measurement
    // 1.5 seconds and its programs 1, half would leave the programs 2.
    program(
        near.path(),
        "mountpoint",
        ": > \"$3.called\"\nsleep 1.5\n: > \"$3.outlived\"",
    );
    let mut run = command(near.path(), &search);
    run.args(["agents-view", "--json"])
        .env("PLANGRAPH_AGENTS_TIMEOUT_S", "6")
        .env("PLANGRAPH_WORKTREE_MOUNTS", &near_drive);
    let data = printed(run);
    assert_eq!(data["hosts"][1]["readable"], true, "{data}");
    // The other host learns the caller's time and keeps to the same quarter.
    for drive in [&near_drive, &far_drive] {
        let mark = |end: &str| std::path::PathBuf::from(format!("{}.{end}", drive.display()));
        assert!(mark("called").exists(), "{data}");
        assert!(!mark("outlived").exists(), "{}: {data}", drive.display());
    }
}

#[test]
fn one_measurement_reads_the_registry_once() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    let registry = computer(path, "box-a", "writer_places = 3\n").to_string();
    // A pipe that is written once: a second reading of the registry gets nothing.
    let pipe = path.join(".config/plangraph/hosts.json");
    hang(&pipe);
    std::thread::spawn(move || fs::write(pipe, registry));
    let data = view(path, "", &["--json", "--local"]);
    let resources = &data["hosts"][0]["resources"];
    for name in ["cores", "memory_gb", "places"] {
        assert!(resources[name]["allowed"].is_number(), "{name}: {data}");
    }
}

/// A collector that is killed, as by the time limit of a WSL guest, leaves its measurement to
/// end by itself, and with it the programs that the measurement runs.
#[test]
fn a_killed_collector_leaves_no_process_after_the_share() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path();
    computer(path, "box-a", "");
    // The core count waits at the host profile until the collector is gone, and then has its
    // line for a reader that is no more.
    let gate = path.join("checkout/configuration/hosts/box-a.toml");
    hang(&gate);
    let drive = drive(path, "drive");
    let search = mounted(path, &[&drive]);
    hanging(path, "mountpoint", "");
    let mut run = command(path, &search);
    run.args(["agents-view", "--json", "--local"])
        .env("PLANGRAPH_WORKTREE_MOUNTS", &drive)
        // A share of two seconds.
        .env("PLANGRAPH_AGENTS_TIMEOUT_S", "8")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let started = Instant::now();
    let mut collector = run.spawn().unwrap();
    let pids = path.join("pids");
    while fs::read_to_string(&pids).map_or(0, |text| text.lines().count()) < 2 {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "no program hangs"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    collector.kill().unwrap();
    collector.wait().unwrap();
    // Whoever still waits for the profile gets it now.
    let mut profile = fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&gate)
        .expect("the measurement waits for the profile");
    profile.write_all(b"host = \"box-a\"\n").unwrap();
    drop(profile);
    std::thread::sleep(Duration::from_millis(2500).saturating_sub(started.elapsed()));
    let left = processes_of(path);
    for pid in &left {
        // SAFETY: a signal to a process of this test's own computer.
        unsafe { libc::kill(*pid, libc::SIGKILL) };
    }
    assert!(left.is_empty(), "{left:?}");
}
