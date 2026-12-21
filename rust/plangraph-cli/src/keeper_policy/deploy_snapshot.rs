//! Batch deployment tree reads against the Keeper's pinned default-branch index.
pub(super) mod objects;
pub(super) mod topology;

use objects::{Change, Objects, Read};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::LazyLock,
    time::{Duration, Instant},
};
use topology::Topology;

pub(super) type History = BTreeMap<String, (Vec<String>, Option<Commit>)>;
type Paths = BTreeSet<Change>;
type RangeCache<'a> = HashMap<(&'a str, &'a str, bool), Rc<HashSet<&'a str>>>;

#[derive(Deserialize)]
pub(super) struct Request {
    repo: PathBuf,
    head: String,
    history: History,
    trailed: BTreeMap<String, Vec<String>>,
    // A host declaration on the item supersedes each train part's Deploy trailers.
    items: BTreeMap<String, bool>,
}

#[derive(Deserialize)]
pub(super) struct Commit {
    subject: String,
    pub(super) date: Option<String>,
    pub(super) merge: Option<Merge>,
}

#[derive(Deserialize)]
pub(super) struct Merge {
    sha: String,
}

struct Scan<'a> {
    request: &'a Request,
    topology: Topology<'a>,
    tagged: BTreeMap<&'a str, Vec<&'a str>>,
    ranges: RefCell<RangeCache<'a>>,
}

impl Request {
    /// Open one repository and prepare independent proofs, sharing tree diffs by object ID.
    pub(super) fn read(self) -> Read<Value> {
        self.read_until(Instant::now() + Duration::from_secs(180))
    }

    /// Return completed proofs within the batch's remaining budget.
    pub(super) fn read_until(self, deadline: Instant) -> Read<Value> {
        let mut objects = Objects::open(&self.repo, deadline)?;
        objects.commit_tree(&self.head)?;
        let mut scan = Scan {
            request: &self,
            topology: Topology::new(&self.history, &self.head, deadline)?,
            tagged: BTreeMap::new(),
            ranges: RefCell::default(),
        };
        for (sha, names) in &self.trailed {
            if self.history.contains_key(sha) {
                for name in names {
                    scan.tagged.entry(name).or_default().push(sha);
                }
            }
        }
        let mut proofs = BTreeMap::new();
        for (key, explicit_hosts) in &self.items {
            if Instant::now() >= deadline {
                break;
            }
            let names = [key.as_str(), key.rsplit(':').next().unwrap_or(key)];
            let tagged: BTreeSet<_> = names
                .iter()
                .filter_map(|name| scan.tagged.get(name))
                .flatten()
                .copied()
                .collect();
            // The index's revert handling also sees partial and merge-body keys.
            // Leave these candidates to the established exact-trailer cancellation reader.
            if tagged.iter().any(|sha| self.history[*sha].1.is_none()) {
                continue;
            }
            if let Ok(proof) = scan.proof(&mut objects, &names, &tagged, *explicit_hosts) {
                proofs.insert(key, proof);
            }
        }
        Ok(json!({
            "proofs": proofs,
            "repository_opens": 1,
            "git_processes": 0,
            "tree_diffs": objects.diff_count(),
            "range_visits": scan.topology.visits(),
        }))
    }
}

impl<'a> Scan<'a> {
    /// Read index parents and merge provenance for an exact pinned commit.
    fn row(&self, sha: &str) -> Read<&'a (Vec<String>, Option<Commit>)> {
        self.request
            .history
            .get(sha)
            .ok_or("missing pinned deploy history")
    }

    /// Read part scope at the same first-parent boundary used by the merge proof.
    fn range(&self, base: &'a str, tip: &'a str, first_parent: bool) -> Read<Rc<HashSet<&'a str>>> {
        let key = (base, tip, first_parent);
        if let Some(range) = self.ranges.borrow().get(&key) {
            return Ok(Rc::clone(range));
        }
        let range = Rc::new(self.topology.range(base, tip, first_parent)?);
        self.ranges.borrow_mut().insert(key, Rc::clone(&range));
        Ok(range)
    }

    /// Verify an introducing merge against the pinned first-parent and second-parent walks.
    fn landing(&self, sha: &'a str) -> Read<Option<&'a str>> {
        let (parents, meta) = self.row(sha)?;
        if self.topology.on_main(sha) {
            return Ok((parents.len() >= 2).then_some(sha));
        }
        let merge = meta
            .as_ref()
            .and_then(|c| c.merge.as_ref())
            .ok_or("unknown deploy landing")?;
        let parents = &self.row(&merge.sha)?.0;
        if parents.len() < 2
            || !self.topology.on_main(&merge.sha)
            || !self.range(&parents[0], &parents[1], false)?.contains(sha)
        {
            return Err("unproven deploy landing");
        }
        Ok(Some(&merge.sha))
    }

    /// Collect scoped change statuses and any per-unit train-part host declarations.
    fn proof(
        &self,
        objects: &mut Objects,
        names: &[&str],
        tagged: &BTreeSet<&'a str>,
        explicit_hosts: bool,
    ) -> Read<Value> {
        static TRAIN: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
                r"(?i)^(?:Landing train [0-9]+\b|batch [A-Za-z0-9_-]+: (?:#[0-9]+ )+\(#[0-9]+\)$)",
            )
            .unwrap()
        });
        let mut paths = Paths::new();
        let mut parts = BTreeMap::new();
        for &sha in tagged {
            let landing = self.landing(sha)?;
            if let Some(merge) = landing {
                let (parents, meta) = self.row(merge)?;
                if let [base, part] = parents.as_slice() {
                    let train =
                        TRAIN.is_match(&meta.as_ref().ok_or("unreadable deploy merge")?.subject);
                    paths.extend(self.part_changes(objects, base, part, merge, names, train)?);
                    if train {
                        self.train_parts(objects, base, part, names, &mut parts)?;
                    }
                    continue;
                }
            }
            paths.extend(
                objects
                    .diff(self.row(sha)?.0.first().map(String::as_str), sha)?
                    .iter()
                    .cloned(),
            );
        }
        for (_, changes) in parts.values() {
            paths.extend(changes.iter().cloned());
        }
        let hosts = if explicit_hosts {
            BTreeMap::new()
        } else {
            part_hosts(objects, &parts)?
        };
        Ok(json!([[self.request.head, tagged, hosts], paths]))
    }

    /// Scope the net landing diff to paths touched by the item and untagged follow-ups.
    fn part_changes(
        &self,
        objects: &mut Objects,
        base: &'a str,
        part: &'a str,
        merge: &'a str,
        names: &[&str],
        train: bool,
    ) -> Read<Paths> {
        let mut own = Vec::new();
        let mut untagged = Vec::new();
        let mut own_merges = vec![merge];
        let mut tagged = false;
        for &sha in self.range(base, part, train)?.iter() {
            let (parents, meta) = self.row(sha)?;
            let raw;
            let trailers = if meta.is_none() {
                raw = objects.raw_plan_items(sha)?;
                raw.as_slice()
            } else {
                self.request
                    .trailed
                    .get(sha)
                    .map(Vec::as_slice)
                    .unwrap_or_default()
            };
            tagged |= !trailers.is_empty();
            if trailers.iter().any(|tag| names.contains(&tag.as_str())) {
                if parents.len() > 1 {
                    own_merges.push(sha);
                } else {
                    own.push(sha);
                }
            } else if trailers.is_empty() && parents.len() < 2 {
                untagged.push(sha);
            }
        }
        let net = objects.diff(Some(base), merge)?;
        if !train && !tagged {
            return Ok(net.iter().cloned().collect());
        }
        if !train && (!own.is_empty() || own_merges.len() > 1) {
            own.extend(untagged);
        }
        let mut touched = HashSet::new();
        for sha in own {
            let diff = objects.diff(self.row(sha)?.0.first().map(String::as_str), sha)?;
            touched.extend(diff.iter().map(|(_, path)| path.clone()));
        }
        for sha in own_merges {
            let mut intersection = None::<HashSet<String>>;
            for parent in &self.row(sha)?.0 {
                let diff = objects.diff(Some(parent), sha)?;
                match &mut intersection {
                    Some(paths) => {
                        paths.retain(|path| diff.iter().any(|(_, candidate)| candidate == path))
                    }
                    None => {
                        intersection = Some(diff.iter().map(|(_, path)| path.clone()).collect())
                    }
                }
            }
            touched.extend(intersection.unwrap_or_default());
        }
        Ok(net
            .iter()
            .filter(|(_, path)| touched.contains(path))
            .cloned()
            .collect())
    }

    /// Walk the nested train's first-parent part merges and deduplicate parts by merge SHA.
    fn train_parts(
        &self,
        objects: &mut Objects,
        base: &'a str,
        part: &'a str,
        names: &[&str],
        out: &mut BTreeMap<&'a str, (&'a str, Paths)>,
    ) -> Read<()> {
        static SYNC: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"(?i)^Train [0-9]+: merge (train|origin/main)\b").unwrap()
        });
        let mut pending = vec![(base, part)];
        while let Some((base, part)) = pending.pop() {
            for &sha in self.range(base, part, true)?.iter() {
                let (parents, meta) = self.row(sha)?;
                let [first, tip] = parents.as_slice() else {
                    continue;
                };
                let raw;
                let subject = if let Some(meta) = meta {
                    meta.subject.as_str()
                } else {
                    raw = objects.message(sha)?;
                    raw.lines().next().unwrap_or_default()
                };
                if let Some(sync) = SYNC.captures(subject) {
                    if sync[1].eq_ignore_ascii_case("train") {
                        pending.push((first, tip));
                    }
                    continue;
                }
                let work = self.range(first, sha, false)?;
                if self.part_has_item(objects, &work, names)? {
                    out.insert(
                        sha,
                        (
                            tip,
                            self.part_changes(objects, first, tip, sha, names, false)?,
                        ),
                    );
                }
            }
        }
        Ok(())
    }

    /// Include original trailer attribution for exceptional indexed rows within a train part.
    fn part_has_item(
        &self,
        objects: &mut Objects,
        work: &HashSet<&str>,
        names: &[&str],
    ) -> Read<bool> {
        for sha in work {
            let raw;
            let tags = if self.row(sha)?.1.is_none() {
                raw = objects.raw_plan_items(sha)?;
                raw.as_slice()
            } else {
                self.request
                    .trailed
                    .get(*sha)
                    .map(Vec::as_slice)
                    .unwrap_or_default()
            };
            if tags.iter().any(|tag| names.contains(&tag.as_str())) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Attach part host declarations only to units touched by that part's own landed diff.
fn part_hosts(
    objects: &mut Objects,
    parts: &BTreeMap<&str, (&str, Paths)>,
) -> Read<BTreeMap<String, BTreeSet<String>>> {
    static UNIT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^deploy/systemd/([^/]+\.(?:service|timer|socket|path))$").unwrap()
    });
    static BIN: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^rust/([^/]+)/src/(?:main\.rs|bin/([^/]+)\.rs)$").unwrap()
    });
    let mut per_unit = BTreeMap::<_, BTreeSet<_>>::new();
    for (merge, (part, paths)) in parts {
        let targets: BTreeSet<_> = paths
            .iter()
            .filter_map(|(status, path)| {
                UNIT.captures(path).map(|m| m[1].to_owned()).or_else(|| {
                    if *status != 'A' {
                        return None;
                    }
                    let m = BIN.captures(path)?;
                    Some(format!("bin:{}", m.get(2).or_else(|| m.get(1))?.as_str()))
                })
            })
            .collect();
        if targets.is_empty() {
            continue;
        }
        let mut hosts = objects.deployment_hosts(merge)?;
        if hosts.is_empty() {
            hosts = objects.deployment_hosts(part)?;
        }
        for target in targets {
            per_unit
                .entry(target)
                .or_default()
                .extend(hosts.iter().cloned());
        }
    }
    Ok(per_unit)
}
