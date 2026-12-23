//! A run that ends between two writes, the scan's included: what the retry finds.
use super::*;
use crate::io::{Error, Receipt, Snapshot, Transport};

/// A writer whose process ends before its first flag.
struct Dies(Http);

impl Transport for Dies {
    fn read(&mut self, project: &str) -> Result<Snapshot, Error> {
        self.0.read(project)
    }
    fn commit(&mut self, fact: &crate::Validated, expected: &str) -> Result<Receipt, Error> {
        self.0.commit(fact, expected)
    }
    fn mark_superseded(&mut self, _: &crate::io::Saved, _: &str) -> Result<(), Error> {
        panic!("killed before the flag")
    }
}

/// A scan over one memory file `a.md`.
struct Scan {
    _root: crate::claude_dir::tests::TempDir,
    cfg: crate::sync::Config,
    memory: std::path::PathBuf,
}

fn scan_of(tag: &str, text: &str) -> Scan {
    use crate::claude_dir::tests::{project, TempDir};
    let root = TempDir::new(tag);
    let projects = root.0.join("projects");
    let dir = project(&projects, "/srv/code/plangraph", &[("a.md", text)]);
    let cfg = crate::sync::Config {
        root: projects,
        state: root.0.join("state"),
        actor: "scanner@a".into(),
        home: "/srv".into(),
    };
    std::fs::create_dir_all(&cfg.state).unwrap();
    crate::sync::set_enabled(&cfg.state, true).unwrap();
    Scan {
        _root: root,
        cfg,
        memory: dir.join("memory"),
    }
}

impl Scan {
    fn run<T: Transport>(&self, memory: &mut Memory<T>, text: &str) -> usize {
        std::fs::write(self.memory.join("a.md"), text).unwrap();
        let caps = crate::http::capabilities();
        match crate::sync::run(memory, &caps, &self.cfg, || 1000).unwrap() {
            crate::sync::Outcome::Ran { manifest, .. } => manifest.counts.inputs,
            other => panic!("expected a run, got {other:?}"),
        }
    }
}

fn text(body: &str) -> String {
    String::from_utf8(file("a.md", body).1).unwrap()
}

#[test]
fn a_scan_killed_before_the_flag_reads_the_file_again_at_its_old_text() {
    let (first, second) = (text("First rule."), text("Second rule."));
    let scan = scan_of("sync-killed", &first);
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    scan.run(&mut memory, &first);
    let mut dies = Memory::new(Dies(session(&graph).transport));
    let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        scan.run(&mut dies, &second)
    }));
    assert!(killed.is_err());
    assert_eq!(bodies(&mut memory).0.len(), 2);
    scan.run(&mut memory, &first);
    assert_eq!(bodies(&mut memory).0, [first]);
}

#[test]
fn a_checkpoint_of_the_released_form_counts_as_not_seen() {
    // The first scan stands for the released one: its receipts and checkpoint.
    let first = text("First rule.");
    let scan = scan_of("sync-released", &first);
    let dir = scan.memory.parent().unwrap().file_name().unwrap();
    let key = format!("{}:a.md", dir.to_str().unwrap());
    let hash = crate::memory_file::content_hash(first.as_bytes());
    let checkpoint = json!({ key: hash }).to_string();
    let graph = Arc::new(Mutex::new(Graph::default()));
    let mut memory = session(&graph);
    scan.run(&mut memory, &first);
    released(&graph);
    std::fs::write(scan.cfg.state.join("checkpoint.json"), checkpoint).unwrap();
    assert!(bodies(&mut memory).0.is_empty());
    assert_eq!(scan.run(&mut memory, &first), 1);
    assert_eq!(bodies(&mut memory).0, std::slice::from_ref(&first));
    assert_eq!(scan.run(&mut memory, &first), 0);
}

type Step = fn(&mut Memory<Http>) -> bool;

fn old(memory: &mut Memory<Http>) -> bool {
    remember(memory, &remembered("a", "Old.")).is_ok()
}
fn new(memory: &mut Memory<Http>) -> bool {
    remember(memory, &remembered("a", "New.")).is_ok()
}
fn new_as_rule(memory: &mut Memory<Http>) -> bool {
    let mut e = remembered("a", "New.");
    e.kind = "Rule".into();
    remember(memory, &e).is_ok()
}
fn old_then_as_rule(memory: &mut Memory<Http>) -> bool {
    let mut e = remembered("a", "Old.");
    e.kind = "Rule".into();
    old(memory) && remember(memory, &e).is_ok()
}
fn old_file(memory: &mut Memory<Http>) -> bool {
    reasons(&import(memory, &[file("a.md", "Old.")])) == [None]
}
fn new_file(memory: &mut Memory<Http>) -> bool {
    reasons(&import(memory, &[file("a.md", "New.")])) == [None]
}
fn new_file_as_decision(memory: &mut Memory<Http>) -> bool {
    reasons(&import(memory, &[typed("project", "a.md", "New.")])) == [None]
}
fn nothing(_: &mut Memory<Http>) -> bool {
    true
}

/// Ends the writer after each single write of `change`, retries, and counts
/// the places it could end.
fn stops(setup: Step, change: Step, from_release: bool) -> usize {
    for writes in 1.. {
        let graph = Arc::new(Mutex::new(Graph::default()));
        let mut memory = session(&graph);
        assert!(setup(&mut memory));
        if from_release {
            released(&graph);
        }
        graph.lock().unwrap().stop_after = Some(writes);
        change(&mut memory);
        if graph.lock().unwrap().stop_after.take() != Some(0) {
            return writes - 1;
        }
        let mut memory = session(&graph);
        assert!(change(&mut memory), "retry after write {writes}");
        let recall = memory.recall("plangraph").unwrap();
        assert_eq!(recall.saved.len(), 1, "after write {writes}");
        assert!(recall.saved[0].content.contains("New."));
    }
    unreachable!()
}

#[test]
fn every_stop_between_two_writes_retries_to_exactly_one_current_record() {
    let points = [
        stops(nothing, new, false),
        stops(old, new, false),
        stops(old, new_as_rule, false),
        stops(old_then_as_rule, new, false),
        stops(nothing, new_file, false),
        stops(old_file, new_file, false),
        stops(old_file, new_file_as_decision, false),
        stops(old, new, true),
        stops(old, new_as_rule, true),
        stops(old_then_as_rule, new, true),
        stops(old_file, new_file, true),
    ];
    println!("stop points: {points:?}");
    assert!(points.iter().all(|n| *n >= 2), "{points:?}");
}
