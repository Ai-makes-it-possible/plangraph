//! Decide whether a lane head still carries work that the default branch does not hold.
//! Every doubt keeps the lane open: a false close loses work, a refusal only waits.
use super::{deploy_snapshot::objects::trailer_values, lane_ancestry};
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
static PROOFS: Mutex<BTreeMap<Proof, Class>> = Mutex::new(BTreeMap::new());

/// Classify one lane head. Without `read`, content is not compared again: a head that is not an
/// ancestor and has no stored proof for these exact commits stays unknown.
pub(super) fn classify(repo: &Path, default: &str, tip: &str, key: &str, read: bool) -> Class {
    let deadline = Instant::now() + BUDGET;
    // `codes` refuses shallow and replaced histories before it answers for any head.
    let tips = BTreeSet::from([tip.to_owned()]);
    let ancestry = gix::open_opts(repo, gix::open::Options::isolated())
        .ok()
        .and_then(|repo| {
            lane_ancestry::codes(&repo, default, &tips, deadline)
                .and_then(|codes| codes.get(tip).copied())
        });
    match ancestry {
        Some(0) => return Class::Merged,
        Some(_) => {}
        None => return Class::Unknown,
    }
    let proof = (
        repo.to_owned(),
        default.to_owned(),
        tip.to_owned(),
        key.to_owned(),
    );
    if let Some(class) = PROOFS.lock().ok().and_then(|all| all.get(&proof).copied()) {
        return class;
    }
    if !read {
        return Class::Unknown;
    }
    let history = History { repo, deadline };
    let class = history.content(default, tip, key).unwrap_or(Class::Unknown);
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
    fn read(&self, args: &[&str], path: Option<&[u8]>) -> Option<Vec<u8>> {
        let time = self.deadline.checked_duration_since(Instant::now())?;
        let mut command = Command::new("git");
        command
            .current_dir(self.repo)
            .args(["--no-replace-objects", "--literal-pathspecs"])
            .args(args);
        if let Some(path) = path {
            command.arg("--").arg(OsStr::from_bytes(path));
        }
        let output = capture(&mut command, time).ok()?;
        output.status.success().then_some(output.stdout)
    }

    /// Paths whose entry differs between two commits; a rename counts as both of its sides.
    fn changed(&self, from: &str, to: &str) -> Option<BTreeSet<Vec<u8>>> {
        let out = self.read(
            &[
                "diff-tree",
                "-r",
                "-z",
                "--no-renames",
                "--name-only",
                "--ignore-submodules=none",
                "--end-of-options",
                from,
                to,
            ],
            None,
        )?;
        Some(
            out.split(|byte| *byte == 0)
                .filter(|path| !path.is_empty())
                .map(<[u8]>::to_vec)
                .collect(),
        )
    }

    /// Compare what the lane changes since its single merge base with the default commit.
    fn content(&self, default: &str, tip: &str, key: &str) -> Option<Class> {
        let bases =
            String::from_utf8(self.read(&["merge-base", "--all", default, tip], None)?).ok()?;
        let [base] = bases.lines().collect::<Vec<_>>()[..] else {
            return None;
        };
        let apart = self.changed(tip, default)?;
        let differing: Vec<_> = self
            .changed(base, tip)?
            .into_iter()
            .filter(|path| apart.contains(path))
            .collect();
        if differing.is_empty() {
            return Some(Class::Identical);
        }
        if differing.len() > PATH_LIMIT {
            return Some(Class::Unmerged);
        }
        // A path the default branch left as it was has not been replaced.
        let moved = self.changed(base, default)?;
        let outside = format!("^{tip}");
        let landed = format!("^{default}");
        let times = self.read(&["log", "--format=%ct", tip, &landed], None)?;
        let newest = String::from_utf8(times)
            .ok()?
            .lines()
            .map(str::parse::<i64>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?
            .into_iter()
            .max()?;
        for path in &differing {
            if !moved.contains(path) {
                return Some(Class::Unmerged);
            }
            let last = String::from_utf8(self.read(
                &["rev-list", "--topo-order", "-n", "1", default, &outside],
                Some(path),
            )?)
            .ok()?;
            if last.trim().is_empty() || !self.replaces(last.trim(), newest, key)? {
                return Some(Class::Unmerged);
            }
        }
        Some(Class::SameItem)
    }

    /// Whether this commit is later than the lane's work, carries the item's trailer and is no revert.
    fn replaces(&self, commit: &str, newest: i64, key: &str) -> Option<bool> {
        let out = self.read(
            &[
                "log",
                "-n",
                "1",
                "--no-show-signature",
                "--format=%ct%n%B",
                commit,
            ],
            None,
        )?;
        let out = String::from_utf8_lossy(&out);
        let (time, message) = out.split_once('\n')?;
        let bare = key.split_once(':').map_or(key, |(_, bare)| bare);
        let reverts = message.starts_with("Revert")
            || message.contains("This reverts commit ")
            || !trailer_values(message, "Dropped-Part").is_empty();
        Some(
            !reverts
                && time.parse::<i64>().ok()? > newest
                && trailer_values(message, "Plan-Item")
                    .iter()
                    .any(|value| value == key || value == bare),
        )
    }
}
