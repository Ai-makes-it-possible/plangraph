//! Is there a valid spec packet for an item on its project's main? (PLAN-CLAIM-GATE)
//! The one answer every writer start gets: nothing about age, no comparison of code paths.

use serde_json::{json, Map, Value};
use std::{path::Path, process::Command, time::Duration};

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
    /// The word of a start without a proven packet, with what is missing.
    pub(crate) fn problem(&self) -> Option<(&'static str, &str)> {
        match self {
            Self::Ok => None,
            Self::NeedsSpec(detail) => Some(("needs_spec", detail)),
            Self::Unknown(detail) => Some(("unknown", detail)),
        }
    }
}

/// Answer for `key` (`project:ID`) from the tree of `rev` in `repo`.
pub(crate) fn packet(repo: &Path, rev: &str, key: &str) -> Answer {
    let id = key.split_once(':').map_or(key, |(_, id)| id);
    if !crate::spec::safe_stem(id) {
        return Answer::NeedsSpec("the key cannot name a spec set".into());
    }
    let files = ["md", "card.yaml", "tree.tsv"].map(|kind| format!("docs/specs/{id}.{kind}"));
    let mut list = vec!["ls-tree", "--name-only", rev, "--"];
    list.extend(files.iter().map(String::as_str));
    let listed = match git(repo, &list) {
        Ok(listed) => listed,
        Err(error) => return Answer::Unknown(error),
    };
    if let Some(file) = files
        .iter()
        .find(|file| !listed.lines().any(|l| l == *file))
    {
        return Answer::NeedsSpec(format!("{file} is not on main"));
    }
    match git(repo, &["cat-file", "blob", &format!("{rev}:{}", files[1])]) {
        Err(error) => Answer::Unknown(error),
        Ok(card) => match crate::spec::load_card(&card) {
            Ok(_) => Answer::Ok,
            Err(error) => Answer::NeedsSpec(format!("{} does not parse: {error}", files[1])),
        },
    }
}

/// Read one object of the repository; a failure names the command.
fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo).args(args);
    let failed = || format!("git {} of the main tree failed", args[0]);
    let output = pg_worker_core::host_command::capture(&mut command, Duration::from_secs(10))
        .map_err(|_| failed())?;
    if !output.status.success() {
        return Err(failed());
    }
    String::from_utf8(output.stdout).map_err(|_| failed())
}

/// Whether the project refuses such a start: `repos.<project>.spec_gate` of the Keeper config is
/// `refuse`. Absent and every other value are `notice`.
pub(crate) fn refuses(config: &Value, project: &str) -> bool {
    config["repos"][project]["spec_gate"] == "refuse"
}

/// Group the records `(key, word)` per project and word, with the number of starts and the keys.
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
    use std::fs;

    /// Run Git in an isolated fixture checkout.
    fn git(repo: &Path, args: &[&str]) {
        let output = git_test_support::command(repo).args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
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
        assert_eq!(packet(whole.path(), "main", "demo:A"), Answer::Ok);
        for missing in 0..3 {
            let mut files = PACKET.to_vec();
            let (name, _) = files.remove(missing);
            let dir = land(&files);
            // Working-tree text is not on main.
            fs::write(dir.path().join("docs/specs").join(name), "x\n").unwrap();
            assert_eq!(
                packet(dir.path(), "main", "demo:A"),
                Answer::NeedsSpec(format!("docs/specs/{name} is not on main"))
            );
        }
        let broken = land(&[PACKET[0], ("A.card.yaml", "{\"cards\": [\n"), PACKET[2]]);
        let Answer::NeedsSpec(detail) = packet(broken.path(), "main", "demo:A") else {
            panic!("a card that does not parse is no packet");
        };
        assert!(
            detail.starts_with("docs/specs/A.card.yaml does not parse: "),
            "{detail}"
        );
        assert!(matches!(
            packet(whole.path(), "no-such-main", "demo:A"),
            Answer::Unknown(_)
        ));
        assert!(matches!(
            packet(whole.path(), "main", "demo:../A"),
            Answer::NeedsSpec(_)
        ));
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
