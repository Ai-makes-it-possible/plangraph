//! Index the default ancestry once, then walk only the part ranges needed by deploy proofs.
use super::{History, Read};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Instant,
};

pub(in crate::keeper_policy) struct Topology<'a> {
    history: &'a History,
    main: HashMap<&'a str, usize>,
    introduced: HashMap<&'a str, usize>,
    boundaries: RefCell<HashMap<&'a str, Rc<Boundary<'a>>>>,
    visits: Cell<u64>,
    deadline: Instant,
}

#[derive(Default)]
struct Boundary<'a> {
    main_prefix: Option<usize>,
    topic: HashSet<&'a str>,
}

impl<'a> Topology<'a> {
    /// Assign each ancestor its earliest containing default commit, in one graph pass.
    pub(in crate::keeper_policy) fn new(
        history: &'a History,
        head: &'a str,
        deadline: Instant,
    ) -> Read<Self> {
        let mut default = Vec::new();
        let mut seen = HashSet::new();
        let mut current = Some(head);
        while let Some(sha) = current {
            check(deadline)?;
            if !seen.insert(sha) {
                return Err("cyclic pinned deploy history");
            }
            default.push(sha);
            current = parents(history, sha)?.first().map(String::as_str);
        }
        let mut main = HashMap::new();
        let mut introduced = HashMap::new();
        for (position, sha) in default.into_iter().rev().enumerate() {
            main.insert(sha, position);
            let mut pending = vec![sha];
            while let Some(sha) = pending.pop() {
                check(deadline)?;
                if let std::collections::hash_map::Entry::Vacant(entry) = introduced.entry(sha) {
                    entry.insert(position);
                    pending.extend(parents(history, sha)?.iter().map(String::as_str));
                }
            }
        }
        Ok(Self {
            history,
            main,
            introduced,
            deadline,
            boundaries: RefCell::default(),
            visits: Cell::default(),
        })
    }

    /// Test whether a commit is on the first-parent default chain.
    pub(super) fn on_main(&self, sha: &str) -> bool {
        self.main.contains_key(sha)
    }

    /// Find authored commits introduced by a first-parent landing, excluding merges.
    pub(in crate::keeper_policy) fn landing_commits(&self, sha: &'a str) -> Read<Vec<&'a str>> {
        if !self.on_main(sha) {
            return Err("delivery landing is off the pinned default chain");
        }
        let landing = parents(self.history, sha)?;
        if landing.len() < 2 {
            return Ok(vec![sha]);
        }
        self.range(&landing[0], sha, false)?
            .into_iter()
            .filter_map(|commit| match parents(self.history, commit) {
                Ok(parents) if parents.len() < 2 => Some(Ok(commit)),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            })
            .collect()
    }

    /// Count range visits after the one-time default history read.
    pub(super) fn visits(&self) -> u64 {
        self.visits.get()
    }

    /// Walk Git's tip-minus-base with a preclassified default prefix.
    pub(super) fn range(
        &self,
        base: &'a str,
        tip: &'a str,
        first_parent: bool,
    ) -> Read<HashSet<&'a str>> {
        let boundary = self.boundary(base)?;
        let mut todo = vec![tip];
        let mut seen = HashSet::new();
        while let Some(sha) = todo.pop() {
            check(self.deadline)?;
            self.visits.set(self.visits.get() + 1);
            if boundary.topic.contains(sha)
                || self.in_prefix(sha, boundary.main_prefix)
                || !seen.insert(sha)
            {
                continue;
            }
            let parents = parents(self.history, sha)?;
            todo.extend(
                parents
                    .iter()
                    .take(if first_parent { 1 } else { parents.len() })
                    .map(String::as_str),
            );
        }
        Ok(seen)
    }

    /// Find a non-default base's own topic ancestors and its shared default prefix.
    fn boundary(&self, base: &'a str) -> Read<Rc<Boundary<'a>>> {
        if let Some(summary) = self.boundaries.borrow().get(base) {
            return Ok(Rc::clone(summary));
        }
        let mut summary = Boundary::default();
        let mut todo = vec![base];
        while let Some(sha) = todo.pop() {
            check(self.deadline)?;
            self.visits.set(self.visits.get() + 1);
            if let Some(&position) = self.main.get(sha) {
                summary.main_prefix = Some(
                    summary
                        .main_prefix
                        .map_or(position, |floor| floor.max(position)),
                );
            } else if !self.in_prefix(sha, summary.main_prefix) && summary.topic.insert(sha) {
                todo.extend(parents(self.history, sha)?.iter().map(String::as_str));
            }
        }
        let summary = Rc::new(summary);
        self.boundaries
            .borrow_mut()
            .insert(base, Rc::clone(&summary));
        Ok(summary)
    }

    /// A default position includes precisely the commits first introduced at or before it.
    fn in_prefix(&self, sha: &str, prefix: Option<usize>) -> bool {
        prefix.is_some_and(|position| {
            self.introduced
                .get(sha)
                .is_some_and(|first| *first <= position)
        })
    }
}

/// Keep incomplete pinned histories out of deployment proofs.
fn parents<'a>(history: &'a History, sha: &str) -> Read<&'a [String]> {
    history
        .get(sha)
        .map(|row| row.0.as_slice())
        .ok_or("missing pinned deploy history")
}

/// Honor the caller's shared deadline while walking history.
pub(super) fn check(deadline: Instant) -> Read<()> {
    if Instant::now() >= deadline {
        Err("deployment batch deadline elapsed")
    } else {
        Ok(())
    }
}
