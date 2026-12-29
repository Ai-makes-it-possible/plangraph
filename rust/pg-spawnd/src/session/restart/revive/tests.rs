//! The restart pass on a made-up computer: process folders, session records, transcripts and a
//! scripted command runner. Nothing here reaches a real tmux, systemd or home folder.

use super::{
    pass,
    start::{self, Shell, Start},
    Report, Revive,
};
use crate::session::restart::lifecycle::Host;
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    fs, io,
    path::PathBuf,
};

pub(super) const SID: &str = "11111111-1111-1111-1111-111111111111";
pub(super) const OTHER: &str = "22222222-2222-2222-2222-222222222222";

/// A made-up computer with the required role `build`.
pub(super) struct Site {
    dir: tempfile::TempDir,
    pub(super) clock: Cell<f64>,
    pub(super) alerts: RefCell<Vec<String>>,
    pub(super) commands: RefCell<Vec<Vec<String>>>,
    /// Exit code and stderr of the start command.
    pub(super) start: RefCell<(i32, String)>,
    /// Whether the started program has ended by the time it is looked at.
    pub(super) dies: Cell<bool>,
    /// A file that appears while the pass looks up the conversation.
    pub(super) on_turn: Cell<Option<&'static str>>,
    /// The tmux verb that fails.
    pub(super) fails: Cell<Option<&'static str>>,
}

impl Host for Site {
    /// The pass never asks the daemon.
    fn roster(&self) -> io::Result<Vec<Value>> {
        Err(io::Error::other("the restart pass reads processes"))
    }
    /// The pass never asks the daemon.
    fn live(&self, _: &Value) -> bool {
        false
    }
    /// The pass starts through `Shell`.
    fn run(&self, _: &[String]) -> io::Result<(i32, String)> {
        Err(io::Error::other("unused"))
    }
    /// A transcript with an assistant line.
    fn assistant_turn(&self, sid: &str) -> bool {
        if let Some(file) = self.on_turn.get() {
            self.write(file, "{}");
        }
        fs::read_to_string(self.path(&format!("claude/projects/p/{sid}.jsonl")))
            .is_ok_and(|text| text.contains("assistant"))
    }
    /// Unused by this pass.
    fn handoff_check(&self, _: Option<(&str, &str)>) -> Result<(), String> {
        Ok(())
    }
    /// Keep the line.
    fn alert(&self, line: &str) {
        self.alerts.borrow_mut().push(line.to_owned());
    }
    /// The made-up clock.
    fn now(&self) -> f64 {
        self.clock.get()
    }
    /// Time passes without sleeping.
    fn wait(&self, seconds: f64) {
        self.clock.set(self.clock.get() + seconds);
    }
}

impl Shell for Site {
    /// Record the command and answer as scripted.
    fn run(&self, argv: &[String]) -> io::Result<(i32, String, String)> {
        self.commands.borrow_mut().push(argv.to_vec());
        if argv.iter().any(|a| a == "new-session") {
            let (code, err) = self.start.borrow().clone();
            return Ok((code, String::new(), err));
        }
        if let Some(verb) = self.fails.get().filter(|v| argv.iter().any(|a| a == v)) {
            if verb == "capture-pane" {
                return Err(io::Error::other("tmux gone"));
            }
            return Ok((1, String::new(), format!("{verb} refused")));
        }
        if argv.iter().any(|a| a == "display-message") {
            let dead = if self.dies.get() { "1\n" } else { "0\n" };
            return Ok((0, dead.into(), String::new()));
        }
        if argv.iter().any(|a| a == "capture-pane") {
            return Ok((0, "No conversation found\n".into(), String::new()));
        }
        Ok((0, String::new(), String::new()))
    }
}

impl Site {
    /// A computer that booted long ago and has memory free.
    pub(super) fn new() -> Self {
        let this = Self {
            dir: tempfile::tempdir().unwrap(),
            clock: Cell::new(1_800_000_000.0),
            alerts: RefCell::default(),
            commands: RefCell::default(),
            start: RefCell::new((0, String::new())),
            dies: Cell::new(false),
            on_turn: Cell::new(None),
            fails: Cell::new(None),
        };
        for dir in [
            "claude/sessions",
            "claude/projects/p",
            "proc",
            "routing/launch",
            "routing/stopped-roles",
            "revive",
            "work",
        ] {
            fs::create_dir_all(this.path(dir)).unwrap();
        }
        this.write("proc/uptime", "90000.0 1.0\n");
        this.free(8000);
        this
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub(super) fn write(&self, name: &str, text: &str) {
        fs::write(self.path(name), text).unwrap();
    }

    /// Free memory in MB.
    pub(super) fn free(&self, megabytes: u64) {
        self.write(
            "proc/meminfo",
            &format!("MemAvailable: {} kB\n", megabytes * 1024),
        );
    }

    pub(super) fn transcript(&self, sid: &str) {
        self.write(
            &format!("claude/projects/p/{sid}.jsonl"),
            "{\"type\":\"assistant\"}\n",
        );
    }

    /// A process of the test's user.
    pub(super) fn process(&self, pid: u32, argv: &[&str]) {
        fs::create_dir_all(self.path(&format!("proc/{pid}"))).unwrap();
        let fields = vec!["0"; 18].join(" ");
        self.write(
            &format!("proc/{pid}/stat"),
            &format!("{pid} (claude) S {fields} 777 0\n"),
        );
        self.write(
            &format!("proc/{pid}/cmdline"),
            &format!("{}\0", argv.join("\0")),
        );
    }

    /// A running session with its record.
    pub(super) fn session(&self, pid: u32, name: &str, sid: &str) {
        self.process(
            pid,
            &[
                "claude",
                "--model",
                "sonnet",
                "--mcp-config",
                "/m.json",
                "--strict-mcp-config",
                "--verbose",
            ],
        );
        let cwd = self.path("work");
        let record = json!({"pid": pid, "procStart": "777", "sessionId": sid, "name": name,
            "cwd": cwd});
        self.write(&format!("claude/sessions/{pid}.json"), &record.to_string());
        self.transcript(sid);
    }

    pub(super) fn end(&self, pid: u32) {
        fs::remove_dir_all(self.path(&format!("proc/{pid}"))).unwrap();
    }

    pub(super) fn pass(&self) -> Report {
        self.run_pass(true)
    }

    pub(super) fn run_pass(&self, apply: bool) -> Report {
        let revive = Revive {
            host: self,
            shell: self,
            config: self.path("claude"),
            proc_root: self.path("proc"),
            memory: self.path("revive"),
            state: self.path("routing"),
            program: PathBuf::from("/opt/claude"),
            local: "box".into(),
            roles: vec!["build".into()],
            boot_quiet_s: 900.0,
        };
        pass(&revive, apply)
    }

    /// The start commands run so far.
    pub(super) fn starts(&self) -> Vec<Vec<String>> {
        self.commands
            .borrow()
            .iter()
            .filter(|argv| argv.iter().any(|a| a == "new-session"))
            .cloned()
            .collect()
    }

    /// Pass `times` times, `apart` seconds apart.
    pub(super) fn passes(&self, times: usize, apart: f64) {
        for _ in 0..times {
            self.pass();
            self.wait(apart);
        }
    }

    /// A role that was seen live once and has ended.
    pub(super) fn ended() -> Self {
        let this = Self::new();
        this.session(10, "build-0001", SID);
        this.pass();
        this.end(10);
        this.wait(60.0);
        this
    }
}

/// A role with a live session is remembered and left alone.
#[test]
fn a_live_role_is_left_alone() {
    let this = Site::new();
    this.session(10, "build-0001", SID);
    this.passes(3, 60.0);
    assert!(this.commands.borrow().is_empty());
    assert!(this.alerts.borrow().is_empty());
}

/// Two looks without a session, then one start with its own conversation and arguments.
#[test]
fn a_role_without_a_live_session_is_resumed_once_after_two_looks() {
    let this = Site::ended();
    this.pass();
    assert!(this.starts().is_empty(), "one look is not enough");
    this.wait(60.0);
    this.pass();
    let starts = this.starts();
    assert_eq!(starts.len(), 1);
    let command = starts[0].join(" ");
    let cwd = this.path("work").display().to_string();
    for part in [
        "systemd-run --user --scope --quiet --collect tmux new-session -d -s build-0001",
        &format!("-c {cwd} systemd-run --user --scope --quiet --collect -- /opt/claude"),
        &format!("--resume {SID} --mcp-config /m.json --strict-mcp-config --model sonnet"),
        "--remote-control build-0001 -n build-0001 Automatic restart of build-0001:",
    ] {
        assert!(command.contains(part), "{part}\n{command}");
    }
    assert!(!command.contains("--verbose"), "{command}");
    this.wait(60.0);
    this.pass();
    assert_eq!(this.starts().len(), 1, "180 s between tries");
}

/// The role's launch record alone names a conversation to resume.
#[test]
fn a_restart_record_is_enough_to_resume_a_role_never_seen_live() {
    let this = Site::new();
    this.transcript(SID);
    let record = json!({"session_id": SID, "session_name": "build-0004", "cwd": this.path("work")});
    this.write("routing/launch/build.json", &record.to_string());
    this.passes(3, 60.0);
    let starts = this.starts();
    assert_eq!(starts.len(), 1);
    assert!(starts[0].join(" ").contains("-s build-0004 "), "{starts:?}");
}

/// Nothing to resume is told once and starts nothing.
#[test]
fn a_missing_record_raises_one_alert_and_no_launch() {
    let this = Site::new();
    this.passes(5, 60.0);
    assert!(this.starts().is_empty());
    let alerts = this.alerts.borrow();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("build"), "{alerts:?}");
}

/// Never without a conversation on disk.
#[test]
fn a_record_without_a_conversation_is_not_started() {
    let this = Site::ended();
    fs::remove_file(this.path(&format!("claude/projects/p/{SID}.jsonl"))).unwrap();
    this.passes(4, 60.0);
    assert!(this.starts().is_empty());
    assert_eq!(this.alerts.borrow().len(), 1);
}

/// Another session of the role wins, with a record or only as a process.
#[test]
fn a_newer_session_of_the_role_however_started_wins() {
    let this = Site::ended();
    this.session(11, "build-0002", OTHER);
    this.passes(4, 60.0);
    assert!(this.starts().is_empty());
    this.end(11);
    this.process(12, &["claude", "-n", "build-0003"]);
    this.passes(4, 60.0);
    assert!(this.starts().is_empty());
    this.end(12);
    this.process(13, &["/opt/claude/versions/2.1.0", "--resume", SID]);
    this.passes(4, 60.0);
    assert!(this.starts().is_empty());
}

/// After the successor ends, the successor's conversation is resumed, not the older one.
#[test]
fn the_newest_conversation_of_the_role_is_resumed() {
    let this = Site::ended();
    this.session(11, "build-0002", OTHER);
    this.pass();
    this.end(11);
    this.passes(3, 60.0);
    let starts = this.starts();
    assert_eq!(starts.len(), 1);
    assert!(starts[0].join(" ").contains(&format!("--resume {OTHER}")));
}

/// A successor that started and ended between two passes is known by the launch record.
#[test]
fn a_newer_launch_record_beats_the_remembered_session() {
    let this = Site::ended();
    this.transcript(OTHER);
    let record = json!({"session_id": OTHER, "session_name": "build-0002", "cwd": "/"});
    this.write("routing/launch/build.json", &record.to_string());
    this.passes(3, 60.0);
    assert!(this.starts()[0]
        .join(" ")
        .contains(&format!("--resume {OTHER}")));
}

/// The newer conversation keeps the model and effort it was launched with.
#[test]
fn a_newer_launch_record_keeps_its_own_model_and_effort() {
    let this = Site::ended();
    this.transcript(OTHER);
    let record = json!({"session_id": OTHER, "session_name": "build-0002", "cwd": "/",
        "model": "opus", "effort": "high"});
    this.write("routing/launch/build.json", &record.to_string());
    this.passes(3, 60.0);
    let command = this.starts()[0].join(" ");
    for part in [
        &format!("--resume {OTHER}"),
        "--model opus",
        "--effort high",
        "--mcp-config /m.json --strict-mcp-config",
    ] {
        assert!(command.contains(part), "{part}\n{command}");
    }
    assert!(!command.contains("sonnet"), "{command}");
}

/// Claude run by node, or with its title rewritten into one argument, is still a session.
#[test]
fn a_script_or_a_rewritten_title_is_read_as_claude() {
    for argv in [
        &["node", "/opt/claude/cli.js", "-n", "build-0003"][..],
        &["claude -n build-0003"][..],
    ] {
        let this = Site::ended();
        this.process(12, argv);
        this.passes(4, 60.0);
        assert!(this.starts().is_empty(), "{argv:?}");
    }
}

/// A checkout on a Windows drive is resumed with its project environment on the Linux side,
/// every other folder without one.
#[cfg(target_os = "linux")]
#[test]
fn a_windows_checkout_is_resumed_with_a_linux_project_environment() {
    for (cwd, guarded) in [("/mnt/c/work/demo", true), ("/srv/work/demo", false)] {
        let this = Site::new();
        let request = Start {
            program: "/opt/claude",
            name: "build-0001",
            cwd,
            sid: SID,
            args: &[],
            prompt: "go on".to_owned(),
        };
        start::start(&this, &|| {}, &request).unwrap();
        let argv = this.starts().remove(0);
        let value = argv
            .iter()
            .position(|arg| arg == "-e")
            .map(|at| argv[at + 1].as_str());
        assert_eq!(value.is_some(), guarded, "{argv:?}");
        if let Some(value) = value {
            assert!(value.starts_with("UV_PROJECT_ENVIRONMENT=/"), "{value}");
            assert!(value.ends_with("/.cache/uv-envs/demo"), "{value}");
            assert!(!value.contains("=/mnt/c/"), "{value}");
        }
    }
}
