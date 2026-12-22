//! What a release by changed input compares: the item's definition and its spec packet.
use super::{policy::Input, Caller, Item, Result};
use pg_worker_core::host_command::capture_until;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Seek, Write};
use std::process::Command;
use std::time::{Duration, Instant};

/// All spec reads of one request share this, because they run under the Keeper's request lock.
pub(super) const GIT_LIMIT: Duration = Duration::from_secs(5);
const SUFFIXES: [&str; 3] = [".md", ".card.yaml", ".tree.tsv"];

impl Caller<'_, '_> {
    /// The work input of one item. An unreadable main fails the request.
    pub(super) fn input(&self, key: &str, item: &Item<'_>) -> Result<Input> {
        match self.inputs(&[(key, item)])?.pop() {
            Some((input, true)) => Ok(input),
            _ => Err("feeder_backoff: cannot read the spec packet on main".into()),
        }
    }

    /// The work input of every item, in order. The flag is false when the item's repository gave
    /// no answer in time; only a successful read may say that a packet is absent.
    pub(super) fn inputs(&self, items: &[(&str, &Item<'_>)]) -> Result<Vec<(Input, bool)>> {
        let mut found = Vec::new();
        let mut projects: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (index, (key, item)) in items.iter().enumerate() {
            let tuple = self.definition(key, item)?;
            let input = Input {
                tuple,
                ..Input::default()
            };
            found.push((input, true));
            projects.entry(&item.project).or_default().push(index);
        }
        let git = self.store.attr_or_none("ctx")?.attr_or_none("git")?;
        if !git.truth()? {
            return Ok(found);
        }
        let mut repositories = Vec::new();
        for (project, members) in projects {
            let project = self.py.text(project)?;
            let path: Option<String> = git.method("repo_path", &[&project])?.decode_json()?;
            let reference: String = git.method("repo_ref", &[&project])?.decode_json()?;
            if let Some(path) = path {
                repositories.push((path, reference, members));
            }
        }
        let until = self.git_until;
        // Read side by side, so one silent repository does not use up the others' time.
        let answers = self.py.native(|| {
            std::thread::scope(|scope| {
                let running: Vec<_> = repositories
                    .iter()
                    .map(|(path, reference, members)| {
                        let ids: Vec<&str> = members
                            .iter()
                            .map(|index| items[*index].0.rsplit(':').next().unwrap_or_default())
                            .collect();
                        // A panic would end the Keeper; a refused thread is no answer.
                        std::thread::Builder::new().spawn_scoped(scope, move || {
                            packets(path, reference, &ids, until, &Instant::now)
                        })
                    })
                    .collect();
                running
                    .into_iter()
                    .map(|read| read.ok()?.join().ok().flatten())
                    .collect::<Vec<_>>()
            })
        });
        for ((.., members), answer) in repositories.iter().zip(answers) {
            match answer {
                Some((commit, specs)) => {
                    for (index, spec) in members.iter().zip(specs) {
                        found[*index].0.spec = spec;
                        found[*index].0.commit = Some(commit.clone());
                    }
                }
                None => {
                    for index in members {
                        found[*index].1 = false;
                    }
                }
            }
        }
        Ok(found)
    }

    /// The digest of the item's Keeper definition and card.
    fn definition(&self, key: &str, item: &Item<'_>) -> Result<String> {
        let field = |name: &str| -> Result<Value> {
            item.row
                .method("get", &[&self.py.text(name)?])?
                .decode_json()
        };
        let mut card = self.query("SELECT * FROM cards WHERE key=?", Some(key))?;
        for row in card.iter_mut().filter_map(Value::as_object_mut) {
            row.remove("updated_at");
            row.remove("key");
        }
        let definition = json!([
            field("title")?,
            field("description")?,
            field("done_criteria")?,
            field("depends_on")?,
            card
        ]);
        Ok(digest(definition.to_string().as_bytes()))
    }
}

/// The commit `reference` names and each item's packet digest at that commit. `None` when git
/// gave no complete answer before `until`.
fn packets(
    path: &str,
    reference: &str,
    ids: &[&str],
    until: Instant,
    now: &dyn Fn() -> Instant,
) -> Option<(String, Vec<Option<String>>)> {
    // Resolved once: a ref that moves during the read cannot mix two commits into one digest.
    let tip = batch_check(path, &format!("{reference}^{{commit}}\n"), until, now)?;
    let commit = tip.first()?.split_once(" commit ")?.0.to_owned();
    let mut wanted = String::new();
    for id in ids {
        for suffix in SUFFIXES {
            wanted.push_str(&format!("{commit}:docs/specs/{id}{suffix}\n"));
        }
    }
    let answers = batch_check(path, &wanted, until, now)?;
    if answers.len() != SUFFIXES.len() * ids.len() {
        return None;
    }
    let specs = answers
        .chunks(SUFFIXES.len())
        .map(|files| {
            let present: String = SUFFIXES
                .iter()
                .zip(files)
                .filter(|(_, line)| !line.ends_with(" missing"))
                .map(|(suffix, line)| format!("{suffix} {line}\n"))
                .collect();
            (!present.is_empty()).then(|| digest(present.as_bytes()))
        })
        .collect();
    Some((commit, specs))
}

/// `git cat-file --batch-check` of the `wanted` lines, started and finished before `until`.
fn batch_check(
    path: &str,
    wanted: &str,
    until: Instant,
    now: &dyn Fn() -> Instant,
) -> Option<Vec<String>> {
    let mut input = tempfile::tempfile().ok()?;
    input
        .write_all(wanted.as_bytes())
        .and_then(|()| input.rewind())
        .ok()?;
    let mut command = Command::new("git");
    command
        .current_dir(path)
        .args(["cat-file", "--batch-check"]);
    pg_worker_core::host_command::isolate_git(&mut command);
    command.stdin(input);
    // No output cap: the answer is one line for each line asked.
    let window = Some((until, until));
    let out = capture_until(&mut command, window, &mut false, false, Ok).ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    // Checked again after the output was read: an answer this late is none.
    (out.status.success() && now() < until).then(|| text.lines().map(str::to_owned).collect())
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The deadline is the request's: git is not started once it has passed, and an answer
    /// read after it is none.
    #[test]
    fn feeder_backoff_spec_read_ends_at_the_request_deadline() {
        let repo = tempfile::tempdir().unwrap();
        for args in [
            &["init", "-qb", "main"][..],
            &["commit", "-q", "--allow-empty", "-m", "empty main"],
        ] {
            let status = pg_worker_core::git_test_support::command(repo.path())
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "{args:?}");
        }
        let path = repo.path().to_str().unwrap();
        let until = Instant::now() + GIT_LIMIT;
        let just_before = move || until - Duration::from_nanos(1);
        let at_the_end = move || until;
        assert!(packets(path, "main", &["ONE"], until, &just_before).is_some());
        assert!(packets(path, "main", &["ONE"], until, &at_the_end).is_none());
        // The first answer in time, the second read at the deadline.
        let reads = std::cell::Cell::new(0);
        let second_late = || {
            reads.set(reads.get() + 1);
            if reads.get() == 1 {
                just_before()
            } else {
                until
            }
        };
        assert!(packets(path, "main", &["ONE"], until, &second_late).is_none());
        assert!(packets(path, "main", &["ONE"], Instant::now(), &Instant::now).is_none());
    }
}
