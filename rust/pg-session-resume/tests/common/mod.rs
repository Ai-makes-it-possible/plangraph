#![allow(dead_code)]
//! Shared fixtures of the lifecycle test binaries.

use pg_session_resume::engine::Config;
use pg_session_resume::host::{Host, JobState, Process};
use pg_session_resume::launch::{Claim, ClaimProcess, Identity};
use pg_session_resume::record::Record;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
pub const SID: &str = "1591af3e-91d1-442a-bc81-f5dd71769181";

pub struct Fake {
    pub now: u64,
    pub mem: Vec<u64>,
    pub mem_reads: std::cell::Cell<usize>,
    pub activity: Option<u64>,
    pub head: Option<String>,
    pub runs: Vec<(Option<PathBuf>, Vec<String>)>,
    pub lines: Vec<String>,
    pub fail_run: bool,
    pub job: Option<JobState>,
    pub resumed_job: Option<String>,
    pub claude_gone: bool,
    /// pid -> start time of the live processes.
    pub procs: HashMap<u32, u64>,
    /// Every pid is unreadable (the /proc entry cannot be parsed).
    pub proc_unknown: bool,
    /// The signalled process does not exit.
    pub survives: bool,
    pub terminated: Vec<(u32, u64)>,
    pub claims: Vec<Claim>,
    pub clean: Option<bool>,
    pub transcript: Option<PathBuf>,
    pub lane_lock_on_terminate: Option<PathBuf>,
    pub lane_lock_on_stop_log: Option<(PathBuf, PathBuf)>,
    /// The log cannot be appended to.
    pub log_fails: bool,
    /// Created as a directory while a stop command runs, so the record's next save fails.
    pub block_on_run: Option<PathBuf>,
    /// While a stop command runs this path becomes a non-empty directory (a file that can no
    /// longer be removed).
    pub jam_on_run: Option<PathBuf>,
    /// The session starts a turn while its worktree is looked up.
    pub busy_on_head: bool,
    pub busy: std::cell::Cell<bool>,
    /// A second path that becomes a directory while a stop command runs.
    pub also_block_on_run: Option<PathBuf>,
    /// This path becomes a directory once a stop line was logged.
    pub block_on_log: Option<PathBuf>,
    /// A Claude job turns busy when the activity is read for the n-th time (1 = the first).
    pub busy_on_activity_read: Option<usize>,
    pub activity_reads: std::cell::Cell<usize>,
    pub job_busy: std::cell::Cell<bool>,
    /// The next n reads of the job state fail (an unreadable runtime that becomes readable).
    pub job_unreadable_reads: std::cell::Cell<usize>,
    /// The session shows this activity once its worktree has been looked up.
    pub active_after_head: Option<u64>,
    pub fresh_activity: std::cell::Cell<Option<u64>>,
    pub children: Option<bool>,
    pub wt_id: Option<String>,
    pub turn_ended: Option<bool>,
}

impl Fake {
    /// Start with an idle, readable runtime and an unchanged checkout.
    pub fn new(now: u64) -> Fake {
        Fake {
            now,
            mem: vec![8000, 9000],
            mem_reads: Default::default(),
            activity: None,
            head: Some(HEAD.into()),
            runs: vec![],
            lines: vec![],
            fail_run: false,
            job: Some(JobState {
                state: "done".into(),
                tasks: Some(0),
            }),
            resumed_job: None,
            claude_gone: false,
            procs: HashMap::new(),
            proc_unknown: false,
            survives: false,
            terminated: vec![],
            claims: vec![],
            clean: Some(true),
            transcript: None,
            lane_lock_on_terminate: None,
            lane_lock_on_stop_log: None,
            log_fails: false,
            block_on_run: None,
            jam_on_run: None,
            busy_on_head: false,
            busy: Default::default(),
            also_block_on_run: None,
            block_on_log: None,
            busy_on_activity_read: None,
            activity_reads: Default::default(),
            job_busy: Default::default(),
            job_unreadable_reads: Default::default(),
            active_after_head: None,
            fresh_activity: Default::default(),
            children: Some(false),
            wt_id: Some("w1".into()),
            turn_ended: Some(true),
        }
    }
}

impl Host for Fake {
    fn now(&self) -> u64 {
        self.now
    }
    fn run(&mut self, cwd: Option<&Path>, argv: &[String]) -> Result<String, String> {
        self.runs.push((cwd.map(Path::to_path_buf), argv.to_vec()));
        if let Some(p) = &self.block_on_run {
            std::fs::create_dir(p).unwrap();
        }
        if let Some(p) = &self.also_block_on_run {
            std::fs::create_dir(p).unwrap();
        }
        if let Some(p) = &self.jam_on_run {
            let _ = std::fs::remove_file(p);
            std::fs::create_dir(p).unwrap();
            std::fs::write(p.join("x"), "x").unwrap();
        }
        if self.fail_run {
            Err("boom".into())
        } else {
            Ok(String::new())
        }
    }
    fn process(&self, pid: u32) -> Process {
        match (self.proc_unknown, self.procs.get(&pid)) {
            (true, _) => Process::Unknown,
            (_, Some(s)) => Process::Live(*s),
            (_, None) => Process::Gone,
        }
    }
    /// Record a detached launch attempt without starting a real agent.
    fn spawn_claim(&mut self, _: &Path, _: &Path, claim: &Claim) -> Result<(), String> {
        self.claims.push(claim.clone());
        if self.fail_run {
            Err("fixture exec failure".into())
        } else {
            Ok(())
        }
    }
    /// Model the reading of an exact process identity.
    fn claim_process(&self, identity: Identity, _: &Claim) -> ClaimProcess {
        match self.process(identity.pid) {
            Process::Gone => ClaimProcess::Gone,
            Process::Unknown => ClaimProcess::Unknown,
            Process::Live(start) if start == identity.start => ClaimProcess::Matches,
            Process::Live(_) => ClaimProcess::Reused,
        }
    }
    /// Terminate the fixture process while checking any expected lane lock.
    fn terminate(&mut self, pid: u32, start: u64) -> Result<(), String> {
        if let Some(path) = &self.lane_lock_on_terminate {
            use pg_session_resume::lock::{Lock, LockError};
            assert!(matches!(Lock::try_acquire(path), Err(LockError::Busy)));
        }
        self.terminated.push((pid, start));
        if self.fail_run || self.survives {
            return Err("still running".into());
        }
        self.procs.remove(&pid);
        Ok(())
    }
    fn job_state(&self, _: &Record) -> Option<JobState> {
        let n = self.job_unreadable_reads.get();
        if n > 0 {
            self.job_unreadable_reads.set(n - 1);
            return None;
        }
        if self.job_busy.get() {
            return Some(JobState {
                state: "working".into(),
                tasks: Some(0),
            });
        }
        self.job.clone()
    }
    fn has_children(&self, _: u32) -> Option<bool> {
        self.children
    }
    fn worktree_id(&self, _: &Path) -> Option<String> {
        self.wt_id.clone()
    }
    fn turn_ended(&self, _: &Record) -> Option<bool> {
        if self.busy.get() {
            return Some(false);
        }
        self.turn_ended
    }
    fn mem_available_mb(&self) -> Option<u64> {
        let i = self.mem_reads.get();
        self.mem_reads.set(i + 1);
        self.mem.get(i).or(self.mem.last()).copied()
    }
    fn git_head(&self, _: &Path) -> Option<String> {
        self.busy.set(self.busy_on_head);
        self.fresh_activity.set(self.active_after_head);
        self.head.clone()
    }
    /// Return the simulated checkout cleanliness.
    fn worktree_clean(&self, _: &Path) -> Option<bool> {
        self.clean
    }
    /// Resolve the fixture's transcript, when set.
    fn transcript_file(&self, _: &Record) -> Option<PathBuf> {
        self.transcript.clone()
    }
    /// Resolve the current fixture job if the simulated roster has learned it.
    fn resumed_job_id(&self, _: &Record) -> Option<String> {
        self.resumed_job.clone()
    }

    /// Supply the host's independent proof of worker retirement.
    fn claude_worker_gone(&self, _: &Record) -> bool {
        self.claude_gone
    }
    fn activity_ts(&self, _: &Record) -> Option<u64> {
        let n = self.activity_reads.get() + 1;
        self.activity_reads.set(n);
        if self.busy_on_activity_read == Some(n) {
            self.job_busy.set(true);
        }
        self.fresh_activity.get().or(self.activity)
    }
    fn log_has(&self, event: &str, fields: &[(&str, &str)]) -> bool {
        self.lines
            .iter()
            .any(|l| pg_session_resume::host::line_has(l, event, fields))
    }
    fn log(&mut self, line: &str) -> bool {
        if self.log_fails {
            return false;
        }
        if let (Some((lock, record)), true) =
            (&self.lane_lock_on_stop_log, line.starts_with("event=stop "))
        {
            use pg_session_resume::lock::{Lock, LockError};
            assert!(matches!(Lock::try_acquire(lock), Err(LockError::Busy)));
            assert_eq!(read(record)["state"], "stopped");
        }
        self.lines.push(line.to_owned());
        if let (Some(p), true) = (&self.block_on_log, line.starts_with("event=stop ")) {
            std::fs::create_dir(p).unwrap();
        }
        true
    }
}

pub struct Rig {
    pub _dir: tempfile::TempDir,
    pub cfg: Config,
    pub wt: PathBuf,
}

pub fn rig(name: &str, extra: Value) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let (launch, pr, wt) = (
        dir.path().join("sessions"),
        dir.path().join("pr"),
        dir.path().join("lane-a"),
    );
    for d in [&launch, &pr, &wt] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut rec = json!({"name": name, "session_name": format!("{name}-0644"), "cwd": wt,
        "session_id": SID, "job_id": &SID[..8], "ts": 1000, "model": "sonnet"});
    rec.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    std::fs::write(launch.join(format!("{name}-0644.json")), rec.to_string()).unwrap();
    let cfg = Config {
        launch_dir: launch,
        pr_dir: pr,
        idle_s: 1800,
        allow: vec!["*-L1".into(), "*-L1-*".into(), "plan-*".into()],
    };
    Rig { _dir: dir, cfg, wt }
}

pub fn record(r: &Rig, name: &str) -> Value {
    serde_json::from_slice(
        &std::fs::read(r.cfg.launch_dir.join(format!("{name}-0644.json"))).unwrap(),
    )
    .unwrap()
}

/// A lane file for the lane every rig uses.
pub fn write(r: &Rig, file: &str, text: &str) {
    std::fs::write(r.cfg.pr_dir.join(file), text).unwrap();
}

/// The status file says DONE with `head`.
pub fn done(r: &Rig, head: &str) {
    write(
        r,
        "lane-a.status",
        &format!("DONE k abc\nlane-a DONE\nHEAD: {head}\nREVIEW: none\nVERDICT: ACCEPT\n"),
    );
}

pub fn read(path: &std::path::Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

pub fn lane_copy(r: &Rig) -> Value {
    read(&r.cfg.pr_dir.join("lane-a.resume.json"))
}

pub fn pending(r: &Rig) -> std::path::PathBuf {
    r.cfg.launch_dir.join("writer-0644.pending")
}

pub fn stopped_job() -> Option<JobState> {
    Some(JobState {
        state: "stopped".into(),
        tasks: Some(0),
    })
}

/// Create an empty fixture commit using configuration scoped to the child process.
pub fn init_git(cwd: &Path) -> String {
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "-qm", "fixture", "--allow-empty"]);
    git(&["rev-parse", "HEAD"])
}
