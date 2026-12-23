//! Is there a valid spec packet for an item on its project's main? (PLAN-CLAIM-GATE)
//! The one answer every claim gets: nothing about age, no comparison of code paths.

use crate::spec::prerequisite_git::Inventory;
use serde_json::{json, Map, Value};
use std::{path::Path, sync::mpsc, time::Instant};

/// The packet of one item at one commit of main.
#[derive(Debug, PartialEq)]
pub(crate) enum Answer {
    Ok,
    /// A file is missing from main, or the card does not parse.
    NeedsSpec(String),
    /// Main or its tree could not be read.
    Unknown(String),
}

impl Answer {
    /// The answer past the gate's deadline: main counts as unreadable.
    pub(crate) fn late() -> Self {
        Self::Unknown("main of the project's repository was not read in time".to_owned())
    }

    /// The word of a claim without a proven packet, with what is missing.
    pub(crate) fn problem(&self) -> Option<(&'static str, &str)> {
        match self {
            Self::Ok => None,
            Self::NeedsSpec(detail) => Some(("needs_spec", detail)),
            Self::Unknown(detail) => Some(("unknown", detail)),
        }
    }
}

/// Answer for `key` (`project:ID`) from the tree of the commit `rev` in `repo` by `deadline`, the
/// one point in time of the whole gate. Past it nothing more is started and no answer is taken.
pub(crate) fn packet(repo: &Path, rev: &str, key: &str, deadline: Instant) -> Answer {
    let (repo, rev, key) = (repo.to_owned(), rev.to_owned(), key.to_owned());
    let thread = std::thread::Builder::new().name("spec-packet".into());
    within(thread, deadline, move || read(&repo, &rev, &key, deadline))
}

/// Run `read` on `thread` and take its answer until `deadline`; a read still running then is left
/// behind. A thread the system refuses makes the packet unreadable.
fn within(
    thread: std::thread::Builder,
    deadline: Instant,
    read: impl FnOnce() -> Answer + Send + 'static,
) -> Answer {
    let left = || deadline.saturating_duration_since(Instant::now());
    if left().is_zero() {
        return Answer::late();
    }
    let (send, answer) = mpsc::channel();
    if thread.spawn(move || send.send(read())).is_err() {
        let why = "the Keeper cannot start a thread to read main";
        return Answer::Unknown(why.to_owned());
    }
    match answer.recv_timeout(left()) {
        Ok(found) if !left().is_zero() => found,
        _ => Answer::late(),
    }
}

/// Milliseconds a test holds the read up, as a stalled object store would.
#[cfg(test)]
pub(crate) static STALL_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Read the packet of `key` from the commit; a stalled object read blocks here.
fn read(repo: &Path, rev: &str, key: &str, deadline: Instant) -> Answer {
    #[cfg(test)]
    std::thread::sleep(std::time::Duration::from_millis(
        STALL_MS.load(std::sync::atomic::Ordering::SeqCst),
    ));
    // The repository is opened only while there is time.
    if Instant::now() >= deadline {
        return Answer::late();
    }
    let id = key.split_once(':').map_or(key, |(_, id)| id);
    let card = match Inventory::read(repo, rev, deadline).and_then(|tree| tree.whole_set_card(id)) {
        Err(error) => return Answer::Unknown(error),
        Ok(Err(missing)) => return Answer::NeedsSpec(missing),
        Ok(Ok(card)) => card,
    };
    match crate::spec::load_card(&card) {
        Ok(()) => Answer::Ok,
        Err(error) => {
            Answer::NeedsSpec(format!("docs/specs/{id}.card.yaml does not parse: {error}"))
        }
    }
}

/// Whether the project refuses such a claim: `repos.<project>.spec_gate` of the Keeper config is
/// `refuse`. Absent and every other value are `notice`.
pub(crate) fn refuses(config: &Value, project: &str) -> bool {
    config["repos"][project]["spec_gate"] == "refuse"
}

/// The projects whose `spec_gate` setting is neither of the two words.
pub(crate) fn odd_modes(config: &Value) -> Vec<&str> {
    let repos = config["repos"].as_object().into_iter().flatten();
    repos
        .filter(|(_, entry)| {
            entry
                .get("spec_gate")
                .is_some_and(|mode| mode != "notice" && mode != "refuse")
        })
        .map(|(project, _)| project.as_str())
        .collect()
}

/// Group the records `(key, word)` per project and word, with their number (`starts`) and the keys.
pub(crate) fn report(rows: &[(String, String)]) -> Value {
    let mut projects: Map<String, Value> = Map::new();
    for (key, word) in rows {
        let project = key.split_once(':').map_or("", |(project, _)| project);
        let entry = projects.entry(project).or_insert_with(|| json!({}));
        if entry[word].is_null() {
            entry[word] = json!({"starts": 0, "keys": []});
        }
        let row = &mut entry[word];
        row["starts"] = json!(row["starts"].as_u64().unwrap_or(0) + 1);
        let keys = row["keys"].as_array_mut().expect("keys is an array");
        if !keys.iter().any(|known| known == key) {
            keys.push(json!(key));
        }
    }
    Value::Object(projects)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::git_test_support;
    use std::{fs, time::Duration};

    /// Run Git in an isolated fixture checkout.
    fn git(repo: &Path, args: &[&str]) -> String {
        let output = git_test_support::command(repo).args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// A deadline no test reaches.
    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }

    /// The packet answer at the commit `main` names.
    fn at_main(repo: &Path, key: &str) -> Answer {
        let head = git(repo, &["rev-parse", "main"]);
        packet(repo, &head, key, soon())
    }

    /// Commit `files` as the whole packet directory of `main`.
    fn land(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-qb", "main"]);
        fs::create_dir_all(dir.path().join("docs/specs")).unwrap();
        for (name, text) in files {
            fs::write(dir.path().join("docs/specs").join(name), text).unwrap();
        }
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "--allow-empty", "-qm", "packet"]);
        dir
    }

    const PACKET: [(&str, &str); 3] = [
        ("A.md", "# A\n"),
        ("A.card.yaml", "{\"cards\":{}}\n"),
        ("A.tree.tsv", "path\n"),
    ];

    #[test]
    fn a_packet_needs_all_three_files_on_main_and_a_card_that_parses() {
        let whole = land(&PACKET);
        assert_eq!(at_main(whole.path(), "demo:A"), Answer::Ok);
        for missing in 0..3 {
            let mut files = PACKET.to_vec();
            let (name, _) = files.remove(missing);
            let dir = land(&files);
            // Working-tree text is not on main.
            fs::write(dir.path().join("docs/specs").join(name), "x\n").unwrap();
            assert_eq!(
                at_main(dir.path(), "demo:A"),
                Answer::NeedsSpec(format!("docs/specs/{name} is not on main"))
            );
        }
        assert_eq!(
            at_main(land(&PACKET[..1]).path(), "demo:A"),
            Answer::NeedsSpec("docs/specs/A.card.yaml is not on main".into())
        );
        let broken = land(&[PACKET[0], ("A.card.yaml", "{\"cards\": [\n"), PACKET[2]]);
        let Answer::NeedsSpec(detail) = at_main(broken.path(), "demo:A") else {
            panic!("a card that does not parse is no packet");
        };
        assert!(
            detail.starts_with("docs/specs/A.card.yaml does not parse: "),
            "{detail}"
        );
        assert!(matches!(
            packet(whole.path(), &"0".repeat(40), "demo:A", soon()),
            Answer::Unknown(_)
        ));
        // Past the deadline the repository is not even opened, neither here nor on the thread.
        let gone = whole.path().join("no-repository");
        let past = Instant::now();
        assert_eq!(
            packet(&gone, &"0".repeat(40), "demo:A", past),
            Answer::late()
        );
        assert_eq!(read(&gone, &"0".repeat(40), "demo:A", past), Answer::late());
        assert!(matches!(
            at_main(whole.path(), "demo:../A"),
            Answer::NeedsSpec(_)
        ));
        #[cfg(unix)]
        {
            std::fs::remove_file(whole.path().join("docs/specs/A.md")).unwrap();
            std::os::unix::fs::symlink("A.tree.tsv", whole.path().join("docs/specs/A.md")).unwrap();
            git(
                whole.path(),
                &["commit", "-qam", "a link is no packet file"],
            );
            assert_eq!(
                at_main(whole.path(), "demo:A"),
                Answer::NeedsSpec("docs/specs/A.md is not on main".into())
            );
        }
    }

    #[test]
    fn an_open_that_outlasts_the_deadline_leaves_the_commit_and_tree_unread() {
        use crate::spec::prerequisite_git::OPEN_STALL;
        let whole = land(&PACKET);
        OPEN_STALL.set(Duration::from_millis(400));
        let deadline = Instant::now() + Duration::from_millis(200);
        // No such commit: looking for it would answer that it is unavailable.
        let found = read(whole.path(), &"0".repeat(40), "demo:A", deadline);
        OPEN_STALL.set(Duration::ZERO);
        let late = "spec tree inventory unavailable within read budget";
        assert_eq!(found, Answer::Unknown(late.into()));
    }

    #[test]
    fn past_the_deadline_nothing_starts_and_no_answer_is_taken() {
        let thread = || std::thread::Builder::new();
        // An answer after the limit is not taken, and the caller does not wait for it.
        let asked = Instant::now();
        let slow = within(thread(), asked + Duration::from_millis(200), || {
            std::thread::sleep(Duration::from_millis(1500));
            Answer::Ok
        });
        assert_eq!(slow, Answer::late());
        assert!(asked.elapsed() < Duration::from_secs(1));
        // With the deadline gone no read starts.
        let (send, started) = mpsc::channel();
        let none = within(thread(), Instant::now(), move || {
            send.send(()).unwrap();
            Answer::Ok
        });
        assert_eq!(none, Answer::late());
        assert!(started.recv().is_err(), "a read started past the deadline");
        // A thread the system refuses: this stack fits in no address space.
        let refused = within(thread().stack_size(1 << 60), soon(), || Answer::Ok);
        assert_eq!(
            refused,
            Answer::Unknown("the Keeper cannot start a thread to read main".into())
        );
    }

    #[test]
    fn a_project_refuses_only_when_its_setting_says_refuse() {
        let config = json!({"repos": {"plain": "/srv/a", "quiet": {"path": "/srv/b"},
            "warn": {"path": "/srv/c", "spec_gate": "notice"},
            "strict": {"path": "/srv/d", "spec_gate": "refuse"}}});
        for project in ["plain", "quiet", "warn", "absent"] {
            assert!(!refuses(&config, project), "{project}");
        }
        assert!(refuses(&config, "strict"));
        assert!(odd_modes(&config).is_empty());
        for odd in [json!(true), json!(1), json!(null), json!("Refuse")] {
            let config = json!({"repos": {"odd": {"path": "/srv/a", "spec_gate": odd}}});
            assert_eq!(odd_modes(&config), ["odd"], "{config}");
            assert!(!refuses(&config, "odd"));
        }
    }

    #[test]
    fn the_report_counts_starts_per_project_and_keeps_unknown_apart() {
        let rows = [
            ("demo:A", "needs_spec"),
            ("demo:A", "needs_spec"),
            ("demo:B", "unknown"),
            ("other:C", "needs_spec"),
        ]
        .map(|(key, word)| (key.to_owned(), word.to_owned()));
        assert_eq!(
            report(&rows),
            json!({"demo": {"needs_spec": {"starts": 2, "keys": ["demo:A"]},
                    "unknown": {"starts": 1, "keys": ["demo:B"]}},
                "other": {"needs_spec": {"starts": 1, "keys": ["other:C"]}}})
        );
    }
}
