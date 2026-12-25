use super::*;
use crate::oversight::probe_fake::FakeProbe;
use serde_json::json;
use std::os::unix::fs::symlink;

struct Computer {
    home: tempfile::TempDir,
    probe: FakeProbe,
    proc_root: PathBuf,
    root: PathBuf,
}

impl Computer {
    /// A home with a root that holds the clone `one`, named only by the writer units' env file.
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let base = home.path().canonicalize().unwrap();
        let (proc_root, root) = (base.join("proc"), base.join("writers"));
        std::fs::create_dir_all(&proc_root).unwrap();
        let mut probe = FakeProbe::default();
        let line = format!("# roots\n{ROOTS}=\"{}\"\n", root.display());
        probe.file(home.path().join(ENV_FILE), 1, 0, line);
        let computer = Self {
            home,
            probe,
            proc_root,
            root,
        };
        computer.clone_of("one", Some("git@example.invalid:acme/demo.git"));
        probe_list(computer)
    }

    fn clone_of(&self, name: &str, origin: Option<&str>) -> PathBuf {
        let clone = self.root.join(name);
        std::fs::create_dir_all(&clone).unwrap();
        git(&clone, &["init", "-q"]).unwrap();
        if let Some(origin) = origin {
            git(&clone, &["remote", "add", "origin", origin]).unwrap();
        }
        clone
    }

    fn program(&self, pid: u32, command: &str, folder: &Path) {
        let dir = self.proc_root.join(pid.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cmdline"), command.replace(' ', "\0")).unwrap();
        symlink(folder, dir.join("cwd")).unwrap();
    }

    fn census(&self, rows: Vec<ListedRun>) -> Result<Census, String> {
        census(&self.probe, self.home.path(), rows, &self.proc_root)
    }
}

/// The fake probe lists a folder from its files: name one below each root entry.
fn probe_list(mut computer: Computer) -> Computer {
    let entry = computer.root.join("one");
    computer.probe.file(entry, 2, 0, "");
    computer
}

fn row(fields: serde_json::Value) -> ListedRun {
    let mut row = json!({"run_id":"r","role":"implement","status":"running"});
    row.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    ListedRun {
        run: serde_json::from_value(row.clone()).unwrap(),
        row,
        spawned: true,
    }
}

fn projects(census: &Census) -> Vec<&str> {
    census
        .writers
        .iter()
        .filter_map(|writer| writer.project.as_deref())
        .collect()
}

#[test]
fn only_a_running_writer_run_is_a_writer_and_every_run_is_activity() {
    let computer = Computer::new();
    let rows = vec![
        row(json!({"item_key":"runs:A","started":100.5})),
        row(json!({"item_key":"review:A","role":"review"})),
        row(json!({"item_key":"queued:A","status":"queued"})),
        row(json!({"item_key":"parked:A","writer_place_released":true})),
        row(json!({"item_key":"dead:A","stale":true})),
        row(json!({"item_keys":["batch:B"],"status":"passed","started":1.0,"ended":200.0})),
    ];
    let census = computer.census(rows).unwrap();
    assert_eq!(projects(&census), ["runs"]);
    let times: Vec<_> = census
        .activity
        .iter()
        .map(|row| (row.project.as_deref(), row.kind.as_str(), row.at))
        .collect();
    assert_eq!(
        times,
        [(Some("runs"), "run", 100), (Some("batch"), "run", 200)]
    );
}

#[test]
fn an_agent_program_in_a_writer_clone_writes_and_an_attended_one_does_not() {
    let computer = Computer::new();
    let clone = computer.root.join("one");
    let attended = computer.home.path().join("checkout");
    std::fs::create_dir_all(&attended).unwrap();
    computer.program(10, "claude -p brief", &attended);
    computer.program(11, "cargo test", &clone);
    computer.program(12, "node server.js", &clone);
    assert!(computer.census(Vec::new()).unwrap().writers.is_empty());
    computer.program(
        13,
        "/usr/bin/node /opt/bin/codex.js exec",
        &clone.join(".git"),
    );
    let census = computer.census(Vec::new()).unwrap();
    let found: Vec<_> = census
        .writers
        .iter()
        .map(|writer| writer.repository.as_deref())
        .collect();
    assert_eq!(found, [Some("acme/demo")]);
    assert_eq!(census.note, None);
}

#[test]
fn a_commit_in_a_writer_clone_is_activity() {
    let computer = Computer::new();
    let clone = computer.root.join("one");
    let identity = ["-c", "user.name=a", "-c", "user.email=a@example.invalid"];
    let commit = ["commit", "-q", "--allow-empty", "-m", "x"];
    git(&clone, &[&identity[..], &commit].concat()).unwrap();
    let census = computer.census(Vec::new()).unwrap();
    assert_eq!(census.activity.len(), 1);
    assert_eq!(census.activity[0].kind, "commit");
    assert_eq!(census.activity[0].repository.as_deref(), Some("acme/demo"));
}

#[test]
fn what_cannot_be_read_is_an_error_and_no_roots_are_noted() {
    let mut computer = Computer::new();
    let clone = computer.clone_of("two", None);
    computer.probe.file(clone.clone(), 3, 0, "");
    computer.program(14, "agy", &clone);
    let error = computer.census(Vec::new()).unwrap_err();
    assert!(error.contains("origin"), "{error}");
    computer.probe.files.clear();
    let census = computer.census(Vec::new()).unwrap();
    assert!(census.note.unwrap().contains("no writer clone roots"));
    computer.probe.reads_fail = true;
    assert!(computer.census(Vec::new()).is_err());
}
