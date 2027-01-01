//! Decide whether a lane head still carries work that the default branch does not hold.
//! Every doubt keeps the lane open: a false close loses work, a refusal only waits.
use super::{deploy_snapshot::objects::trailer_values, lane_ancestry, merge_scope};
use pg_worker_core::host_command::capture;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::{Duration, Instant},
};

#[cfg(test)]
pub(super) mod tests;

/// More differing paths than this are not proven one by one.
const PATH_LIMIT: usize = 200;
/// Proofs name full commit ids, so they never expire. The cap only bounds memory.
const PROOF_LIMIT: usize = 4096;
const BUDGET: Duration = Duration::from_secs(10);

/// What one lane head is, measured against one pinned default commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Class {
    /// The head is an ancestor of the default commit.
    Merged,
    /// Every path the lane changes is byte-identical on the default commit.
    Identical,
    /// Every differing path was replaced by a later commit of the same item.
    SameItem,
    /// At least one path is real work that the default branch does not hold.
    Unmerged,
    /// Git could not prove any of the above.
    Unknown,
}

impl Class {
    /// The class and proof names that a close result carries.
    pub(super) fn names(self) -> (&'static str, Option<&'static str>) {
        match self {
            Self::Merged => ("merged", None),
            Self::Identical => ("superseded", Some("identical")),
            Self::SameItem => ("superseded", Some("same_item")),
            Self::Unmerged => ("unmerged", None),
            Self::Unknown => ("unknown", None),
        }
    }

    /// Whether the default branch already holds everything this head has.
    pub(super) fn finished(self) -> bool {
        matches!(self, Self::Merged | Self::Identical | Self::SameItem)
    }
}

type Proof = (PathBuf, String, String, String);
type Entry = Option<(u16, Option<gix::ObjectId>)>;
static PROOFS: Mutex<BTreeMap<Proof, Class>> = Mutex::new(BTreeMap::new());

/// Classify one lane head. Without `read`, content is not compared again: a head that is not an
/// ancestor and has no stored proof for these exact commits stays unknown.
pub(super) fn classify(repo: &Path, default: &str, tip: &str, key: &str, read: bool) -> Class {
    let deadline = Instant::now() + BUDGET;
    let proof = proof_of(repo, default, tip, key);
    // `codes` refuses shallow and replaced histories before it answers for any head, also for
    // one that already has a stored proof.
    let tips = BTreeSet::from([tip.to_owned()]);
    let ancestry = gix::open_opts(repo, gix::open::Options::isolated())
        .ok()
        .and_then(|repo| {
            lane_ancestry::codes(&repo, default, &tips, deadline)
                .and_then(|codes| codes.get(tip).copied())
        });
    match ancestry {
        Some(0) => Class::Merged,
        Some(_) => match stored(&proof) {
            Some(class) => class,
            None if read => compare(proof, deadline),
            None => Class::Unknown,
        },
        None => Class::Unknown,
    }
}

/// Store the content proof of every `(head, item key)` that is not an ancestor, so that a later
/// frozen read finds it. Heads left when the deadline passes stay unproven until the next call.
pub(super) fn prove(repo: &Path, default: &str, heads: &[(String, String)], deadline: Instant) {
    let tips: BTreeSet<String> = heads.iter().map(|(tip, _)| tip.clone()).collect();
    let Some(codes) = gix::open_opts(repo, gix::open::Options::isolated())
        .ok()
        .and_then(|opened| {
            lane_ancestry::codes(&opened, default, &tips, deadline)
                .map(|codes| codes.into_iter().collect::<BTreeMap<_, _>>())
        })
    else {
        return;
    };
    for (tip, key) in heads {
        if Instant::now() >= deadline {
            return;
        }
        let proof = proof_of(repo, default, tip, key);
        if codes.get(tip.as_str()) == Some(&1) && stored(&proof).is_none() {
            compare(proof, deadline.min(Instant::now() + BUDGET));
        }
    }
}

fn proof_of(repo: &Path, default: &str, tip: &str, key: &str) -> Proof {
    (
        repo.to_owned(),
        default.to_owned(),
        tip.to_owned(),
        key.to_owned(),
    )
}

fn stored(proof: &Proof) -> Option<Class> {
    PROOFS.lock().ok()?.get(proof).copied()
}

/// Compare the content of one head that is not an ancestor and remember a definite answer.
fn compare(proof: Proof, deadline: Instant) -> Class {
    let history = History {
        repo: &proof.0,
        deadline,
    };
    let class = history
        .content(&proof.1, &proof.2, &proof.3)
        .unwrap_or(Class::Unknown);
    if class != Class::Unknown {
        if let Ok(mut all) = PROOFS.lock() {
            if all.len() >= PROOF_LIMIT {
                all.clear();
            }
            all.insert(proof, class);
        }
    }
    class
}

struct History<'a> {
    repo: &'a Path,
    deadline: Instant,
}

impl History<'_> {
    /// Run one bounded read; any failure makes the whole answer unknown.
    fn read(&self, args: &[&str]) -> Option<Vec<u8>> {
        let time = self.deadline.checked_duration_since(Instant::now())?;
        let mut command = Command::new("git");
        command
            .current_dir(self.repo)
            .arg("--no-replace-objects")
            .args(args);
        let output = capture(&mut command, time).ok()?;
        output.status.success().then_some(output.stdout)
    }

    /// Paths whose entry differs between two commits; a rename counts as both of its sides.
    fn changed(&self, from: &str, to: &str) -> Option<BTreeSet<Vec<u8>>> {
        let out = self.read(&[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--name-only",
            "--ignore-submodules=none",
            "--end-of-options",
            from,
            to,
        ])?;
        Some(
            out.split(|byte| *byte == 0)
                .filter(|path| !path.is_empty())
                .map(<[u8]>::to_vec)
                .collect(),
        )
    }

    /// Compare what the lane changes since its single merge base with the default commit.
    fn content(&self, default: &str, tip: &str, key: &str) -> Option<Class> {
        let bases = String::from_utf8(self.read(&["merge-base", "--all", default, tip])?).ok()?;
        let [base] = bases.lines().collect::<Vec<_>>()[..] else {
            return None;
        };
        // Only the lane's own paths are listed: the default side may be arbitrarily large.
        let repo = gix::open_opts(self.repo, gix::open::Options::isolated()).ok()?;
        let at = |commit: &str| gix::ObjectId::from_hex(commit.as_bytes()).ok();
        let (base_id, tip_id, default_id) = (at(base)?, at(tip)?, at(default)?);
        let mut differing = Vec::new();
        for path in self.changed(base, tip)? {
            self.deadline.checked_duration_since(Instant::now())?;
            if entry(&repo, tip_id, &path)? != entry(&repo, default_id, &path)? {
                differing.push(path);
            }
        }
        if differing.is_empty() {
            return Some(Class::Identical);
        }
        if differing.len() > PATH_LIMIT {
            return Some(Class::Unknown); // an incomplete comparison proves neither answer
        }
        let outside = format!("^{tip}");
        let landed = format!("^{default}");
        let times = self.read(&["log", "--format=%ct", tip, &landed])?;
        let newest = String::from_utf8(times)
            .ok()?
            .lines()
            .map(str::parse::<i64>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?
            .into_iter()
            .max()?;
        for path in &differing {
            // A path the default branch left as it was has not been replaced.
            if entry(&repo, base_id, path)? == entry(&repo, default_id, path)? {
                return Some(Class::Unmerged);
            }
            let last = self.decided_by(&repo, default, path)?;
            // Empty when the lane already reaches the deciding commit.
            let unseen = self.read(&["rev-list", "-n", "1", &last, &outside])?;
            if unseen.is_empty() || !self.replaces(&last, newest, key)? {
                return Some(Class::Unmerged);
            }
        }
        Some(Class::SameItem)
    }

    /// The commit that gave `path` the entry it has on `from`. A merge that only takes the side
    /// which changed the path is followed into that side. A merge that chose anything else, for
    /// example an older version over a newer one, is itself the commit that decided.
    fn decided_by(&self, repo: &gix::Repository, from: &str, path: &[u8]) -> Option<String> {
        let mut at = gix::ObjectId::from_hex(from.as_bytes()).ok()?;
        let wanted = entry(repo, at, path)?;
        loop {
            self.deadline.checked_duration_since(Instant::now())?;
            let parents: Vec<_> = repo
                .find_commit(at)
                .ok()?
                .parent_ids()
                .map(|id| id.detach())
                .collect();
            let held = parents
                .iter()
                .map(|parent| entry(repo, *parent, path))
                .collect::<Option<Vec<_>>>()?;
            let next = if !held.is_empty() && held.iter().all(|one| *one == wanted) {
                Some(parents[0])
            } else {
                self.supplier(repo, &parents, &held, &wanted, path)?
            };
            match next {
                Some(parent) => at = parent,
                None => return Some(at.to_string()),
            }
        }
    }

    /// The parent whose side a merge took: it holds the wanted entry, and every parent that
    /// holds another one left the path as their merge base had it.
    fn supplier(
        &self,
        repo: &gix::Repository,
        parents: &[gix::ObjectId],
        held: &[Entry],
        wanted: &Entry,
        path: &[u8],
    ) -> Option<Option<gix::ObjectId>> {
        'candidates: for (candidate, _) in
            parents.iter().zip(held).filter(|(_, one)| *one == wanted)
        {
            for (other, one) in parents.iter().zip(held).filter(|(_, one)| *one != wanted) {
                let (left, right) = (candidate.to_string(), other.to_string());
                let bases = self.read(&["merge-base", "--all", &left, &right])?;
                let bases = String::from_utf8(bases).ok()?;
                let [base] = bases.lines().collect::<Vec<_>>()[..] else {
                    return None;
                };
                let base = gix::ObjectId::from_hex(base.as_bytes()).ok()?;
                if entry(repo, base, path)? != *one {
                    continue 'candidates;
                }
            }
            return Some(Some(*candidate));
        }
        Some(None)
    }

    /// Whether this commit is later than the lane's work, carries the item's trailer and is no revert.
    fn replaces(&self, commit: &str, newest: i64, key: &str) -> Option<bool> {
        let out = self.read(&[
            "log",
            "-n",
            "1",
            "--no-show-signature",
            "--format=%ct%n%B",
            commit,
        ])?;
        let out = String::from_utf8_lossy(&out);
        let (time, message) = out.split_once('\n')?;
        let bare = key.split_once(':').map_or(key, |(_, bare)| bare);
        // A cited commit that the shared predicate cannot resolve still counts here.
        let reverts = merge_scope::cancels(message)
            || message
                .to_ascii_lowercase()
                .contains("this reverts commit ");
        Some(
            !reverts
                && time.parse::<i64>().ok()? > newest
                && trailer_values(message, "Plan-Item")
                    .iter()
                    .any(|value| value == key || value == bare),
        )
    }
}

/// What one commit holds at exactly this path: a mode and object id, or nothing. A directory
/// counts only as a directory, so later changes inside it do not count as changes of the path.
fn entry(repo: &gix::Repository, commit: gix::ObjectId, path: &[u8]) -> Option<Entry> {
    let tree = repo.find_commit(commit).ok()?.tree().ok()?;
    let found = tree
        .lookup_entry_by_path(Path::new(OsStr::from_bytes(path)))
        .ok()?;
    Some(found.map(|entry| {
        let mode = entry.mode();
        let id = (!mode.is_tree()).then(|| entry.object_id());
        (mode.value(), id)
    }))
}
