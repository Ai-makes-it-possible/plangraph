use super::scan;
use crate::agent_view::inventory::local;
use pg_worker_core::run::group_unix::proc_start_time;
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::atomic::{AtomicU64, Ordering},
};

#[path = "agent_view_job_tests.rs"]
mod jobs;

/// A PID recycled across the command-line read supplies no process identity.
#[test]
fn a_process_that_changes_during_its_read_is_omitted() {
    let mut start = 7;
    let found = super::command(Path::new("process"), |path| {
        match path.file_name()?.to_str()? {
            "stat" => Some(format!("51 (worker) S 1 51 {}{start} 0", "0 ".repeat(16))),
            "cmdline" => {
                start = 8;
                Some("claude\0".to_owned())
            }
            _ => None,
        }
    });
    assert!(found.is_none(), "{found:?}");
}

const BOOT: f64 = 1_000_000.0;
pub(super) const NOW: f64 = BOOT + 500.0;
pub(super) const HERE: &str = "here";

/// A computer in a temporary folder: a home, its spawner state and a made process table.
pub(super) struct Computer(PathBuf);

impl Computer {
    pub(super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("pg-processes-{}-{n}", std::process::id()));
        let computer = Self(root);
        computer.put("proc/stat", format!("cpu 0\nbtime {}\n", BOOT as u64));
        for folder in ["state/runs", "state/sessions", "home/.claude/jobs"] {
            fs::create_dir_all(computer.0.join(folder)).unwrap();
        }
        computer
    }
    pub(super) fn path(&self, at: &str) -> PathBuf {
        self.0.join(at)
    }
    pub(super) fn put(&self, at: &str, text: impl ToString) {
        let path = self.path(at);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text.to_string()).unwrap();
    }
    /// A process that started `after` seconds after the boot, in the folder `cwd`.
    pub(super) fn process(&self, pid: u32, parent: u32, after: u64, argv: &[&str], cwd: &str) {
        let start = after * 100;
        self.started(pid, parent, start, argv, cwd);
    }
    fn started(&self, pid: u32, parent: u32, start: u64, argv: &[&str], cwd: &str) {
        let zeros = "0 ".repeat(16);
        self.put(
            &format!("proc/{pid}/stat"),
            format!("{pid} (a (b) c) S {parent} {pid} {zeros}{start} 0\n"),
        );
        let line: String = argv.iter().map(|arg| format!("{arg}\0")).collect();
        self.put(&format!("proc/{pid}/cmdline"), line);
        let folder = self.path(cwd);
        fs::create_dir_all(&folder).unwrap();
        symlink(folder, self.path(&format!("proc/{pid}/cwd"))).unwrap();
    }
    pub(super) fn view(&self) -> Value {
        let home = self.path("home");
        let found = scan(&self.path("proc"), &home);
        local(&home, &self.path("state"), HERE, NOW, Some(found))
    }
    pub(super) fn rows(&self) -> Vec<Value> {
        let mut rows = self.view()["agents"].as_array().unwrap().clone();
        rows.sort_by_key(|row| row["name"].as_str().unwrap().to_owned());
        rows
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Real processes, whose identities a record can hold and prove alive.
pub(super) struct Sleeper(pub(super) Child, pub(super) u64);

impl Sleeper {
    pub(super) fn new() -> Self {
        let child = Command::new("sleep").arg("60").spawn().unwrap();
        let start = proc_start_time(Path::new("/proc"), child.id()).unwrap();
        Self(child, start)
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn every_program_started_by_hand_gets_one_row() {
    let computer = Computer::new();
    let tree = "home/trees/build";
    computer.process(11, 1, 100, &["claude", "-p", "--model", "model-a"], tree);
    computer.process(
        12,
        1,
        100,
        &["/opt/bin/codex", "-c", "model=model-b", "exec"],
        tree,
    );
    computer.process(
        13,
        1,
        100,
        &["opencode", "run", "--model=sub/model-c", "go"],
        tree,
    );
    let gemini = "/usr/lib/node_modules/@google/gemini-cli/dist/index.js";
    computer.process(14, 1, 100, &["node", gemini, "-m", "model-d"], tree);
    computer.process(15, 1, 100, &["agy"], tree);
    let rows = computer.rows();
    let seen: Vec<_> = rows
        .iter()
        .map(|row| (row["runtime"].as_str().unwrap(), row["model"].as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            ("agy", None),
            ("claude", Some("model-a")),
            ("codex", Some("model-b")),
            ("gemini", Some("model-d")),
            ("opencode", Some("sub/model-c")),
        ]
    );
    for row in &rows {
        assert_eq!(row["started_by"], "hand", "{row}");
        assert_eq!(row["folder"], "build", "{row}");
        assert_eq!(row["state"], "running", "{row}");
        assert_eq!(row["age_s"], 400.0, "{row}");
    }
}

#[test]
fn a_process_with_a_record_is_one_row_of_that_record() {
    let computer = Computer::new();
    let agents = [
        ("claude", Sleeper::new()),
        ("codex", Sleeper::new()),
        ("opencode", Sleeper::new()),
        ("gemini", Sleeper::new()),
    ];
    for (program, sleeper) in &agents {
        let pid = sleeper.0.id();
        computer.started(pid, 1, sleeper.1, &[program, "run"], "home/trees/build");
        computer.put(
            &format!("state/runs/run-{program}/record.json"),
            json!({"run_id":format!("run-{program}"),"status":"running","role":"implement",
                "item_key":"alpha:BUILD-1","pid":pid,"pid_start":sleeper.1}),
        );
    }
    let rows = computer.rows();
    let names: Vec<_> = rows
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["run-claude", "run-codex", "run-gemini", "run-opencode"]
    );
    for row in &rows {
        assert_eq!(row["started_by"], "spawner", "{row}");
        assert_eq!(row["folder"], "build", "{row}");
        assert_eq!(row["state"], "running", "{row}");
    }
}

#[test]
fn a_claude_session_is_joined_to_its_record_by_the_session_id() {
    let computer = Computer::new();
    computer.process(21, 1, 100, &["claude"], "home/trees/build");
    computer.put(
        "home/.claude/sessions/21.json",
        json!({"pid":21,"procStart":"10000","sessionId":"abc","status":"busy"}),
    );
    computer.put(
        "home/.claude/jobs/job-1/state.json",
        json!({"sessionId":"abc","state":"working","name":"nightly"}),
    );
    let rows = computer.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["name"], "nightly");
    assert_eq!(rows[0]["started_by"], "claude");
}

#[test]
fn helpers_and_servers_are_no_agents() {
    let computer = Computer::new();
    let helpers: [&[&str]; 9] = [
        &["claude", "bg-spare"],
        &["claude bg-pty-host /tmp/socket"],
        &["claude", "--model", "model-a", "daemon", "run"],
        &["claude", "mcp", "serve"],
        &["codex", "app-server", "--listen"],
        &["codex", "mcp-server"],
        &["opencode", "serve", "--service"],
        &["node", "/usr/lib/node_modules/playwright/cli.js"],
        &["zsh", "-c", "claude -p hello"],
    ];
    for (pid, argv) in (31..).zip(helpers) {
        computer.process(pid, 1, 100, argv, "home/trees/build");
    }
    assert_eq!(computer.rows(), Vec::<Value>::new());
}

#[test]
fn a_wrapper_and_its_program_are_one_agent() {
    let computer = Computer::new();
    let wrapper = "/usr/lib/node_modules/@openai/codex/bin/codex.js";
    computer.process(41, 1, 100, &["node", wrapper, "exec"], "home/trees/build");
    computer.process(
        42,
        41,
        101,
        &["/usr/lib/vendor/codex", "exec"],
        "home/trees/build",
    );
    let rows = computer.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
}

#[test]
fn no_text_of_a_command_line_is_copied() {
    let computer = Computer::new();
    let prompt = "please use sk-prompt-secret for alpha:BUILD-7 in /srv/somebody/x";
    computer.process(
        51,
        1,
        100,
        &["claude", "--api-key", "sk-argument-secret", "-p", prompt],
        "home",
    );
    let rows = computer.rows();
    assert_eq!(rows[0]["item"], "alpha:BUILD-7");
    assert_eq!(rows[0]["project"], "alpha");
    assert_eq!(rows[0]["folder"], Value::Null, "a home is not named");
    assert_eq!(rows[0]["name"], "claude-51");
    let text = computer.view().to_string();
    for word in ["sk-argument", "sk-prompt", "somebody", "please"] {
        assert!(!text.contains(word), "{word} in {text}");
    }
}

/// Process folders use the same personal-name rule as mounts.
#[test]
fn a_users_name_is_omitted_at_every_depth() {
    use super::named;

    let home = Path::new("/fixture/accounts/example-user");
    for folder in [
        "/fixture/accounts/example-user",
        "/fixture/accounts/example-user/build/deep/example-user",
        "/work/deep/example-user",
        "/run/media/other-user/deep/other-user",
        "/fixture/media/other-user/deep/other-user",
    ] {
        assert_eq!(named(Path::new(folder), home), None, "{folder}");
    }
    assert_eq!(
        named(
            Path::new("/fixture/accounts/example-user/build/deep/output"),
            home
        )
        .as_deref(),
        Some("output")
    );
    let computer = Computer::new();
    computer.process(51, 1, 100, &["claude"], "home/trees/deep/home");
    computer.process(52, 1, 100, &["codex"], "home/trees/deep/output");
    let rows = computer.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["folder"], Value::Null);
    assert_eq!(rows[1]["folder"], "output");
}

#[test]
fn the_item_comes_from_the_brief_on_the_input_or_else_from_the_branch() {
    let computer = Computer::new();
    computer.process(61, 1, 100, &["claude", "-p"], "home/trees/one");
    computer.put("brief.md", "# brief\nImplement alpha:BUILD-2 now.\n");
    fs::create_dir_all(computer.path("proc/61/fd")).unwrap();
    symlink(computer.path("brief.md"), computer.path("proc/61/fd/0")).unwrap();
    computer.process(62, 1, 100, &["codex", "exec"], "home/trees/two/deep");
    computer.put("home/trees/two/.git", "gitdir: ../../git-two\n");
    computer.put("home/git-two/HEAD", "ref: refs/heads/codex/WEB-A-3\n");
    let rows = computer.rows();
    assert_eq!(rows[0]["item"], "alpha:BUILD-2");
    assert_eq!(rows[1]["item"], "WEB-A-3");
}

#[test]
fn a_session_name_is_taken_only_when_it_holds_nothing_private() {
    let computer = Computer::new();
    let given = [
        (71, "peer", "routing-1a2b", "routing-1a2b"),
        (72, "derived", "build-9f", "build-9f"),
        (73, "derived", "somebody-9f", "claude-73"),
        (74, "", "fix the key sk-abc", "claude-74"),
    ];
    for (pid, source, name, _) in given {
        computer.process(pid, 1, 100, &["claude"], "home/trees/build");
        computer.put(
            &format!("home/.claude/sessions/{pid}.json"),
            json!({"pid":pid,"procStart":"10000","name":name,"nameSource":source}),
        );
    }
    let mut names: Vec<_> = computer
        .rows()
        .iter()
        .map(|row| row["name"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    let mut expected: Vec<_> = given.iter().map(|(.., shown)| shown.to_string()).collect();
    expected.sort();
    assert_eq!(names, expected);
}

#[test]
fn a_process_table_that_cannot_be_read_fails_only_its_own_part() {
    let computer = Computer::new();
    computer.put(
        "state/runs/run-a/record.json",
        json!({"run_id":"run-a","status":"running"}),
    );
    let home = computer.path("home");
    let found = scan(&computer.path("no-such-folder"), &home);
    let view = local(&home, &computer.path("state"), HERE, NOW, Some(found));
    assert_eq!(view["agents"].as_array().unwrap().len(), 1);
    assert_eq!(
        view["failed_sources"],
        json!([{"source":"processes","reason":"missing"}])
    );
}

/// Count an unrecorded batch writer in the normal resource frame.
#[test]
fn hand_started_writer_branch_is_counted_in_resource_history() {
    let computer = Computer::new();
    let tree = "home/trees/build";
    computer.put(
        &format!("{tree}/.git/HEAD"),
        "ref: refs/heads/codex/batch-fixture\n",
    );
    computer.put(
        &format!("{tree}/BRIEF.md"),
        "Plan item: fixture:HAND-WRITER\n",
    );
    computer.process(11, 1, 100, &["codex"], tree);
    computer.process(12, 1, 100, &["claude", "-p"], "home/trees/review");
    fs::remove_dir(computer.path("state/runs")).unwrap();
    let mut host = computer.view();
    let writer = host["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["writer"] == true)
        .unwrap();
    assert_eq!(writer["item"], "fixture:HAND-WRITER");
    assert_eq!(writer["project"], "fixture");
    host["last_contact_at"] = json!("2026-11-21T11:00:00Z");
    let frame =
        pg_worker_core::resource_history::Frame::capture(NOW as i64, &json!({"hosts":[host]}));
    assert_eq!(frame.hosts[HERE].writers, Some(1));
}

/// Recycling during the last detail read invalidates even an exact job identity.
#[test]
fn a_process_recycled_while_reading_environ_is_omitted() {
    use std::{ffi::CString, io::Write, os::unix::ffi::OsStrExt};

    let computer = Computer::new();
    computer.process(51, 1, 100, &["claude"], "home/trees/worker");
    let environ = computer.path("proc/51/environ");
    let path = CString::new(environ.as_os_str().as_bytes()).unwrap();
    // SAFETY: the path is a valid C string in the fixture directory.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let stat = computer.path("proc/51/stat");
    let recycled = fs::read_to_string(&stat).unwrap().replace("10000", "10001");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut file = fs::OpenOptions::new().write(true).open(environ).unwrap();
            fs::write(stat, recycled).unwrap();
            file.write_all(b"CLAUDE_CODE_SESSION_ID=other\0").unwrap();
        });
        let running = scan(&computer.path("proc"), &computer.path("home")).unwrap();
        assert!(running.is_empty());
    });
}
