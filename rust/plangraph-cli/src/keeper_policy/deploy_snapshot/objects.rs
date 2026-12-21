//! Read trees from the pinned repository and share exact immutable tree comparisons.
use super::topology::check;
use gix::ObjectId;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
    rc::Rc,
    sync::LazyLock,
    time::Instant,
};

pub(super) type Change = (char, String);
pub(super) type Read<T> = Result<T, &'static str>;
type Tree = BTreeMap<String, Entry>;
type Diff = Rc<Vec<Change>>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Entry {
    id: ObjectId,
    mode: u16,
}

pub(in crate::keeper_policy) struct Objects {
    repo: gix::Repository,
    commits: HashMap<String, ObjectId>,
    trees: HashMap<ObjectId, Rc<Tree>>,
    diffs: HashMap<(Option<ObjectId>, ObjectId), Diff>,
    plans: HashMap<String, Rc<Vec<String>>>,
    messages: HashMap<String, Rc<str>>,
    deadline: Instant,
}

impl Objects {
    /// Open the object store without inheriting repository redirects or running Git.
    pub(in crate::keeper_policy) fn open(path: &Path, deadline: Instant) -> Read<Self> {
        check(deadline)?;
        let mut repo = gix::open_opts(path, gix::open::Options::isolated())
            .map_err(|_| "cannot open deploy repository")?;
        repo.object_cache_size_if_unset(16 * 1024 * 1024);
        Ok(Self {
            repo,
            commits: HashMap::new(),
            trees: HashMap::new(),
            diffs: HashMap::new(),
            plans: HashMap::new(),
            messages: HashMap::new(),
            deadline,
        })
    }

    /// Read and cache the tree named by an exact commit object.
    pub(super) fn commit_tree(&mut self, sha: &str) -> Read<ObjectId> {
        check(self.deadline)?;
        if let Some(id) = self.commits.get(sha) {
            return Ok(*id);
        }
        let id = ObjectId::from_hex(sha.as_bytes()).map_err(|_| "invalid deploy commit")?;
        let commit = self
            .repo
            .find_commit(id)
            .map_err(|_| "missing deploy commit")?;
        let tree = commit
            .tree_id()
            .map_err(|_| "missing deploy tree")?
            .detach();
        self.commits.insert(sha.to_owned(), tree);
        Ok(tree)
    }

    /// Compare two committed trees with the same no-renames status classes as diff-tree.
    pub(super) fn diff(&mut self, before: Option<&str>, after: &str) -> Read<Diff> {
        let before = before.map(|sha| self.commit_tree(sha)).transpose()?;
        let after = self.commit_tree(after)?;
        if before == Some(after) {
            return Ok(Rc::default());
        }
        if let Some(diff) = self.diffs.get(&(before, after)) {
            return Ok(Rc::clone(diff));
        }
        let tree = |id| Entry { id, mode: 0o040000 };
        let mut changes = Vec::new();
        self.compare(before.map(tree), Some(tree(after)), "", &mut changes)?;
        let diff = Rc::new(changes);
        self.diffs.insert((before, after), Rc::clone(&diff));
        Ok(diff)
    }

    /// Read the net changes a landing introduced on the default ref.
    pub(in crate::keeper_policy) fn first_parent_diff(&mut self, sha: &str) -> Read<Diff> {
        check(self.deadline)?;
        let id = ObjectId::from_hex(sha.as_bytes()).map_err(|_| "invalid landing commit")?;
        let parent = self
            .repo
            .find_commit(id)
            .map_err(|_| "missing landing commit")?
            .parent_ids()
            .next()
            .map(|parent| parent.to_string());
        self.diff(parent.as_deref(), sha)
    }

    /// Count distinct tree pairs compared in this repository invocation.
    pub(super) fn diff_count(&self) -> usize {
        self.diffs.len()
    }

    /// Decode a tree once and keep raw modes for executable and type changes.
    fn entries(&mut self, id: ObjectId) -> Read<Rc<Tree>> {
        if let Some(entries) = self.trees.get(&id) {
            return Ok(Rc::clone(entries));
        }
        let tree = self.repo.find_tree(id).map_err(|_| "missing deploy tree")?;
        let mut entries = Tree::new();
        for entry in tree.iter() {
            check(self.deadline)?;
            let entry = entry.map_err(|_| "invalid deploy tree")?;
            let name = std::str::from_utf8(entry.filename().as_ref())
                .map_err(|_| "invalid deploy path")?;
            entries.insert(
                name.to_owned(),
                Entry {
                    id: entry.object_id(),
                    mode: entry.mode().value(),
                },
            );
        }
        let entries = Rc::new(entries);
        self.trees.insert(id, Rc::clone(&entries));
        Ok(entries)
    }

    /// Descend only into differing subtrees, retaining both sides of path type changes.
    fn compare(
        &mut self,
        before: Option<Entry>,
        after: Option<Entry>,
        path: &str,
        out: &mut Vec<Change>,
    ) -> Read<()> {
        check(self.deadline)?;
        if before == after {
            return Ok(());
        }
        let directory = |entry: Entry| entry.mode & 0o170000 == 0o040000;
        let old_tree = before.filter(|entry| directory(*entry));
        let new_tree = after.filter(|entry| directory(*entry));
        if old_tree.is_some() || new_tree.is_some() {
            if let Some(status) = leaf(
                before.filter(|entry| !directory(*entry)),
                after.filter(|entry| !directory(*entry)),
            ) {
                out.push((status, path.to_owned()));
            }
            let old = old_tree
                .map(|entry| self.entries(entry.id))
                .transpose()?
                .unwrap_or_default();
            let new = new_tree
                .map(|entry| self.entries(entry.id))
                .transpose()?
                .unwrap_or_default();
            for name in old
                .keys()
                .chain(new.keys().filter(|name| !old.contains_key(*name)))
            {
                let child = if path.is_empty() {
                    name.clone()
                } else {
                    format!("{path}/{name}")
                };
                self.compare(old.get(name).copied(), new.get(name).copied(), &child, out)?;
            }
        } else if let Some(status) = leaf(before, after) {
            out.push((status, path.to_owned()));
        }
        Ok(())
    }

    /// Read Deploy trailers from the same immutable merge or topic commit as its diff.
    pub(super) fn deployment_hosts(&mut self, sha: &str) -> Read<BTreeSet<String>> {
        Ok(trailer_values(&self.message(sha)?, "Deploy")
            .iter()
            .flat_map(|value| value.split(|c: char| c.is_whitespace() || c == ','))
            .filter(|word| {
                !word.is_empty()
                    && word
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            })
            .map(str::to_owned)
            .collect())
    }

    /// Read original plan trailers when the work index suppresses cancellation metadata.
    pub(in crate::keeper_policy) fn raw_plan_items(&mut self, sha: &str) -> Read<Rc<Vec<String>>> {
        if let Some(items) = self.plans.get(sha) {
            return Ok(Rc::clone(items));
        }
        let items = Rc::new(trailer_values(&self.message(sha)?, "Plan-Item"));
        self.plans.insert(sha.to_owned(), Rc::clone(&items));
        Ok(items)
    }

    /// Read each exact commit message once across the repository's candidate proofs.
    pub(super) fn message(&mut self, sha: &str) -> Read<Rc<str>> {
        check(self.deadline)?;
        if let Some(message) = self.messages.get(sha) {
            return Ok(Rc::clone(message));
        }
        let id = ObjectId::from_hex(sha.as_bytes()).map_err(|_| "invalid deploy commit")?;
        let commit = self
            .repo
            .find_commit(id)
            .map_err(|_| "missing deploy commit")?;
        let message: Rc<str> = std::str::from_utf8(commit.message_raw_sloppy().as_ref())
            .map(Rc::from)
            .map_err(|_| "invalid deploy commit message")?;
        self.messages.insert(sha.to_owned(), Rc::clone(&message));
        Ok(message)
    }
}

/// Return a leaf status, including executable-mode changes and type changes.
fn leaf(before: Option<Entry>, after: Option<Entry>) -> Option<char> {
    match (before, after) {
        (None, Some(_)) => Some('A'),
        (Some(_), None) => Some('D'),
        (Some(old), Some(new)) if old != new => {
            Some(if old.mode & 0o170000 == new.mode & 0o170000 {
                'M'
            } else {
                'T'
            })
        }
        _ => None,
    }
}

/// Decode trailing trailer paragraphs, preserving continued values as a single trailer.
pub(in crate::keeper_policy) fn trailer_values(message: &str, label: &str) -> Vec<String> {
    static PARAGRAPH: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\n[ \t]*\n").unwrap());
    static TRAILER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^[A-Za-z0-9][A-Za-z0-9-]*:[ \t]*\S").unwrap());
    let paragraphs: Vec<_> = PARAGRAPH.split(message.trim_matches('\n')).collect();
    let mut values = Vec::new();
    for paragraph in paragraphs.iter().skip(1).rev() {
        if paragraph.is_empty()
            || !paragraph
                .lines()
                .enumerate()
                .all(|(i, line)| TRAILER.is_match(line) || (i > 0 && line.starts_with([' ', '\t'])))
        {
            break;
        }
        let mut matched = false;
        for line in paragraph.lines() {
            if line.starts_with([' ', '\t']) {
                if matched {
                    if let Some(value) = values.last_mut() {
                        let value: &mut String = value;
                        value.push(' ');
                        value.push_str(line.trim());
                    }
                }
            } else {
                let (key, value) = line.split_once(':').expect("validated trailer");
                matched = key.eq_ignore_ascii_case(label);
                if matched {
                    values.push(value.trim().to_owned());
                }
            }
        }
    }
    values
}
