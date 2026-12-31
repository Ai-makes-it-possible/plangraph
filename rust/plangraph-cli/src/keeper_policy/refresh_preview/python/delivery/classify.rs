//! Attribute changed paths to the authored commits of one immutable landing.
use super::plain::{self, PlainLanding};
use crate::keeper_policy::{
    deploy_snapshot::{
        objects::{Objects, Read},
        topology::Topology,
        History,
    },
    refresh_preview::claim_landings::{names_item, Observation},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

#[cfg(test)]
std::thread_local! {
    pub(super) static NET_DIFF_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Delivery {
    code: BTreeSet<String>,
    /// Items whose own change the landed diff no longer holds.
    reverted: BTreeSet<String>,
    pub(super) plain: Option<PlainLanding>,
}

impl Delivery {
    /// Require the contributing commit's own trailer and qualifying diff.
    pub(super) fn delivers(&self, key: &str, local: bool) -> bool {
        names_item(self.code.iter(), key, local)
    }

    /// The item's commit changed files, but the landing kept none of that change.
    pub(super) fn lost(&self, key: &str, local: bool) -> bool {
        !self.delivers(key, local) && names_item(self.reverted.iter(), key, local)
    }
}

const MAX_ENTRIES: usize = 256;
const MAX_BYTES: usize = 16 * 1024 * 1024;
type DiffKey = (PathBuf, gix::ObjectId);

/// Bound raw landing comparisons across all repositories of one adapter.
#[derive(Default)]
pub(super) struct DiffCache {
    entries: BTreeMap<DiffKey, Entry>,
    bytes: usize,
    clock: u64,
}

struct Entry {
    diff: Arc<Landed>,
    bytes: usize,
    used: u64,
}

impl DiffCache {
    /// Take an owned reference to one requested full object ID and record its use.
    fn hit(&mut self, repo: &Path, sha: &str) -> Option<Arc<Landed>> {
        let id = gix::ObjectId::from_hex(sha.as_bytes()).ok()?;
        let entry = self.entries.get_mut(&(repo.to_owned(), id))?;
        self.clock += 1;
        entry.used = self.clock;
        Some(Arc::clone(&entry.diff))
    }

    /// Charge owned buffers and allow for the cache key, map nodes and shared owner.
    fn remember(&mut self, repo: &Path, sha: &str, diff: Arc<Landed>) -> bool {
        let Ok(id) = gix::ObjectId::from_hex(sha.as_bytes()) else {
            return false;
        };
        let key = (repo.to_owned(), id);
        let bytes = diff.bytes() + key.0.capacity() + 3 * size_of::<(DiffKey, Entry)>() + 192;
        self.insert(
            key,
            Entry {
                diff,
                bytes,
                used: 0,
            },
        )
    }

    /// Insert a complete value, giving up the least recently used entries if needed.
    fn insert(&mut self, key: DiffKey, mut entry: Entry) -> bool {
        if entry.bytes > MAX_BYTES {
            return false;
        }
        if let Some(prior) = self.entries.remove(&key) {
            self.bytes -= prior.bytes;
        }
        let mut evicted = false;
        while self.entries.len() == MAX_ENTRIES || self.bytes + entry.bytes > MAX_BYTES {
            let key = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .expect("a full cache has an oldest entry")
                .0
                .clone();
            self.bytes -= self
                .entries
                .remove(&key)
                .expect("oldest entry is present")
                .bytes;
            evicted = true;
        }
        self.clock += 1;
        entry.used = self.clock;
        self.bytes += entry.bytes;
        self.entries.insert(key, entry);
        evicted
    }
}

/// Own requested hits and a bounded set of completed reads across the unlocked work.
pub(super) struct Batch<'a> {
    requested: &'a BTreeSet<String>,
    hits: BTreeMap<&'a str, Arc<Landed>>,
    completed: Option<DiffCache>,
    evicted: bool,
}

impl<'a> Batch<'a> {
    /// Fetch just the requested repository and IDs under the interpreter lock.
    pub(super) fn new(
        repo: &Path,
        requested: &'a BTreeSet<String>,
        cache: Option<&mut DiffCache>,
    ) -> Self {
        let completed = cache.is_some().then(DiffCache::default);
        let hits = cache
            .map(|cache| {
                requested
                    .iter()
                    .filter_map(|sha| Some((sha.as_str(), cache.hit(repo, sha)?)))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            requested,
            hits,
            completed,
            evicted: false,
        }
    }

    /// Read misses in the native worker, retaining only complete comparisons.
    fn read(&mut self, repo: &Path, objects: &mut Objects, sha: &str) -> Read<Arc<Landed>> {
        if let Some(diff) = self.hits.get(sha) {
            return Ok(Arc::clone(diff));
        }
        let diff = Arc::new(Landed::read(objects, sha)?);
        if let Some(completed) = &mut self.completed {
            self.evicted |= completed.remember(repo, sha, Arc::clone(&diff));
        }
        Ok(diff)
    }

    /// Merge completed reads into the current owner in their original access order.
    pub(super) fn publish(self, cache: &mut DiffCache) {
        let Some(completed) = self.completed else {
            return;
        };
        if self.evicted {
            // A completed read displaced from this batch would already have displaced older entries.
            cache.entries.clear();
            cache.bytes = 0;
        }
        let mut completed: Vec<_> = completed.entries.into_iter().collect();
        completed.sort_unstable_by_key(|(_, entry)| entry.used);
        for (key, entry) in completed {
            cache.insert(key, entry);
        }
    }
}

/// Read every requested landing from the same pinned graph within the warming budget.
pub(super) fn classify<'a>(
    repo: &Path,
    head: &str,
    history: &History,
    batch: &mut Batch<'a>,
    plain_main: bool,
    fixed: Option<&str>,
    deadline: Instant,
) -> BTreeMap<&'a str, Delivery> {
    let (Ok(mut objects), Ok(topology)) = (
        Objects::open(repo, deadline),
        Topology::new(history, head, deadline),
    ) else {
        return BTreeMap::new();
    };
    let before = fixed.map(|fixed| plain::ancestors(history, fixed));
    let requested = batch.requested;
    requested
        .iter()
        .filter_map(|sha| {
            let commits = topology.landing_commits(sha).ok()?;
            let mut delivery = Delivery::default();
            let names = objects.raw_plan_items(sha).ok()?;
            let old = before
                .as_ref()
                .is_some_and(|before| before.contains(sha.as_str()));
            let mut early = BTreeSet::new();
            let landed = batch.read(repo, &mut objects, sha).ok()?;
            for commit in commits {
                // The pinned index retains ancestry but removes cancelled work receipts.
                if history.get(commit)?.1.is_none() {
                    continue;
                }
                let direct = commit == sha.as_str();
                let observation = if direct {
                    landed.observe_direct(&mut objects, sha, &names)
                } else {
                    Observation::read(&mut objects, commit)
                }
                .ok()?;
                if observation.delivery_names().is_empty() {
                    continue;
                }
                if !direct && !landed.keeps(&mut objects, commit, &observation).ok()? {
                    delivery
                        .reverted
                        .extend(observation.delivery_names().iter().cloned());
                    continue;
                }
                delivery
                    .code
                    .extend(observation.delivery_names().iter().cloned());
                if old {
                    early.extend(observation.code_names().iter().cloned());
                }
            }
            if plain_main && !(names.is_empty() && early.is_empty()) {
                delivery.plain = PlainLanding::from_commit(history.get(sha)?, &names, early);
            }
            Some((sha.as_str(), delivery))
        })
        .collect()
}

type File = Option<(gix::ObjectId, u16)>;

/// What one landing changed against its first parent, records aside.
struct Landed {
    base: Option<String>,
    files: Vec<(String, File)>,
}

impl Landed {
    /// Read the net diff and the files it leaves behind.
    fn read(objects: &mut Objects, sha: &str) -> Read<Self> {
        #[cfg(test)]
        NET_DIFF_READS.with(|reads| reads.set(reads.get() + 1));
        let base = objects.parent(sha)?;
        let paths: BTreeSet<String> = objects
            .first_parent_diff(sha)?
            .iter()
            .map(|(_, path)| path.clone())
            .collect();
        let files = paths
            .into_iter()
            .map(|path| {
                let tip = objects.file(sha, &path)?;
                Ok((path, tip))
            })
            .collect::<Read<_>>()?;
        Ok(Self { base, files })
    }

    /// Measure the retained payload and its dynamic buffers.
    fn bytes(&self) -> usize {
        size_of::<Self>()
            + 2 * size_of::<usize>()
            + self.base.as_ref().map_or(0, String::capacity)
            + self.files.capacity() * size_of::<(String, File)>()
            + self
                .files
                .iter()
                .map(|(path, _)| path.capacity())
                .sum::<usize>()
    }

    /// Build the existing authored observation from the same paths for a non-merge landing.
    fn observe_direct(
        &self,
        objects: &mut Objects,
        sha: &str,
        names: &[String],
    ) -> Read<Observation> {
        let message = objects.message(sha)?;
        let paths = if names.is_empty() || objects.is_merge(sha)? {
            Vec::new()
        } else {
            self.files.iter().map(|(path, _)| path.as_str()).collect()
        };
        serde_json::from_value(serde_json::json!({
            "names": names, "subject": message.lines().next().unwrap_or_default(), "paths": paths
        }))
        .map_err(|_| "invalid authored landing observation")
    }

    /// Whether the net diff still holds a file or a changed line of this commit.
    fn keeps(&self, objects: &mut Objects, commit: &str, own: &Observation) -> Read<bool> {
        let parent = objects.parent(commit)?;
        for path in own.work_paths() {
            let after = objects.file(commit, path)?;
            // A renamed file that kept its content still carries the change.
            if after.is_some() && self.files.iter().any(|(_, file)| *file == after) {
                return Ok(true);
            }
            let Ok(position) = self.files.binary_search_by(|(name, _)| name.cmp(path)) else {
                continue;
            };
            let tip = self.files[position].1;
            if tip == after {
                return Ok(true);
            }
            let before = file_at(objects, parent.as_deref(), path)?;
            let base = file_at(objects, self.base.as_deref(), path)?;
            let [before, after, base, tip] = [
                objects.bytes(before)?,
                objects.bytes(after)?,
                objects.bytes(base)?,
                objects.bytes(tip)?,
            ];
            if !gained(&before, &after).is_disjoint(&gained(&base, &tip))
                || !gained(&after, &before).is_disjoint(&gained(&tip, &base))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The file at `path` before a commit; a root commit has none.
fn file_at(objects: &mut Objects, sha: Option<&str>, path: &str) -> Read<File> {
    sha.map_or(Ok(None), |sha| objects.file(sha, path))
}

/// Lines with a letter or digit that occur more often in `after` than in `before`.
fn gained<'a>(before: &'a [u8], after: &'a [u8]) -> BTreeSet<&'a [u8]> {
    let mut counts = BTreeMap::<&[u8], isize>::new();
    for (text, step) in [(after, 1), (before, -1)] {
        for line in text.split(|byte| *byte == b'\n') {
            if line.iter().any(u8::is_ascii_alphanumeric) {
                *counts.entry(line).or_default() += step;
            }
        }
    }
    counts.retain(|_, count| *count > 0);
    counts.into_keys().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Bound the adapter as a whole and evict the least recently requested entry.
    #[test]
    fn closing_pass_reuses_complete_landing_diffs_with_bounded_lru() {
        let repo = Path::new("fixture");
        let peer = Path::new("peer");
        let id = |value| format!("{value:040x}");
        let empty = Arc::new(Landed {
            base: None,
            files: Vec::new(),
        });
        let mut cache = DiffCache::default();
        for number in 0..MAX_ENTRIES {
            assert!(!cache.remember(repo, &id(number), Arc::clone(&empty)));
        }
        assert!(cache.hit(repo, &id(0)).is_some());
        assert!(cache.remember(peer, &id(MAX_ENTRIES), empty));
        assert_eq!(cache.entries.len(), MAX_ENTRIES);
        assert!(cache.hit(repo, &id(1)).is_none());
        assert!(cache.hit(repo, &id(0)).is_some());
        let mut cache = DiffCache::default();
        let large = |size| {
            Arc::new(Landed {
                base: None,
                files: vec![("x".repeat(size), None)],
            })
        };
        assert!(!cache.remember(repo, &id(1), large(MAX_BYTES / 2)));
        assert!(cache.remember(peer, &id(1), large(MAX_BYTES / 2)));
        assert!(cache.hit(repo, &id(1)).is_none());
        assert!(!cache.remember(peer, &id(2), large(MAX_BYTES)));
        assert!(cache.hit(peer, &id(1)).is_some());
        assert!(cache.hit(peer, &id(2)).is_none());
        assert!(cache.bytes <= MAX_BYTES);
    }
}
