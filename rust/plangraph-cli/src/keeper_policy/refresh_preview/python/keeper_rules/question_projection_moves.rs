//! Candidate locations and fields carried by a batch rehome.
use super::{resolve, text_work, Fields, Object, Projection, Python, Result};
use std::collections::BTreeSet;

/// Reachable keys and the latest possible move, which gets first chance at lookup time.
#[derive(Clone)]
pub(super) struct Locations {
    pub(super) keys: BTreeSet<String>,
    pub(super) preferred: String,
}

impl Projection {
    /// Add a move when the stored snapshot leaves the destination available.
    pub(super) fn rehome<'py>(
        &mut self,
        py: &'py Python,
        store: &Object<'py>,
        locations: Locations,
        destination: String,
    ) -> Result<()> {
        if !self.spend(text_work(destination.len()))
            || resolve(py, store, &destination)? != destination
        {
            return Ok(());
        }
        self.load(py, store, &destination)?;
        if self.rows[&destination].stored == Some(true) {
            return Ok(());
        }
        let mut sources = BTreeSet::new();
        let mut moved = Fields::default();
        for key in locations.keys {
            if key == destination {
                continue;
            }
            if !self.spend(text_work(key.len())) {
                return Ok(());
            }
            self.load(py, store, &key)?;
            let association_count = self.rows[&key].fields.len();
            if association_count == 0 {
                continue;
            }
            if !self.spend(association_count) {
                return Ok(());
            }
            moved.merge(&self.rows[&key].fields);
            sources.insert(key);
        }
        if sources.is_empty() || !self.spend(moved.len()) {
            return Ok(());
        }
        let alias_work = self
            .locations
            .values()
            .map(|possible| possible.keys.len())
            .sum::<usize>();
        if !self.spend(
            alias_work + ((self.locations.len() + sources.len()) * text_work(destination.len())),
        ) {
            return Ok(());
        }
        for possible in self.locations.values_mut() {
            if !possible.keys.is_disjoint(&sources) {
                possible.keys.insert(destination.clone());
                if sources.contains(&possible.preferred) {
                    possible.preferred.clone_from(&destination);
                }
            }
        }
        for source in sources {
            let possible = self
                .locations
                .entry(source.clone())
                .or_insert_with(|| Locations {
                    keys: BTreeSet::from([source.clone()]),
                    preferred: source,
                });
            possible.keys.insert(destination.clone());
            possible.preferred.clone_from(&destination);
        }
        self.rows
            .get_mut(&destination)
            .expect("loaded destination")
            .fields
            .merge(&moved);
        Ok(())
    }
}
