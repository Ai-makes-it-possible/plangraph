//! Candidate locations and fields carried by a batch rehome.
use super::{resolve, text_work, Fields, Object, Projection, Python, Result};
use std::collections::{BTreeMap, BTreeSet};

/// Moves keep the item ID, so only keys with the same ID can become aliases of each other.
pub(super) type Aliases = BTreeMap<String, BTreeMap<String, Locations>>;

fn item_id(key: &str) -> &str {
    key.split_once(':').map_or(key, |(_, id)| id)
}

/// Reachable keys and the latest possible move, which gets first chance at lookup time.
#[derive(Clone)]
pub(super) struct Locations {
    pub(super) keys: BTreeSet<String>,
    pub(super) preferred: String,
}

impl Locations {
    fn single(key: &str) -> Self {
        Self {
            keys: BTreeSet::from([key.to_owned()]),
            preferred: key.to_owned(),
        }
    }
}

impl Projection {
    fn candidates(&self, key: &str) -> Option<&Locations> {
        self.locations.get(item_id(key))?.get(key)
    }

    /// Charge for copying the keys that this operation can reach.
    pub(super) fn locations(&mut self, key: &str) -> Option<Locations> {
        let units = self
            .candidates(key)
            .map_or(text_work(key.len()), |locations| {
                locations.keys.iter().map(|key| text_work(key.len())).sum()
            });
        self.spend(units).then(|| {
            self.candidates(key)
                .cloned()
                .unwrap_or_else(|| Locations::single(key))
        })
    }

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
            let fields = &self.rows[&key].fields;
            moved.merge(fields);
            if key == locations.preferred {
                moved.current = fields.current;
            }
            sources.insert(key);
        }
        if sources.is_empty() || !self.spend(moved.len()) {
            return Ok(());
        }
        let id = item_id(&destination);
        let units = self.locations.get(id).map_or(0, |aliases| {
            aliases
                .values()
                .map(|possible| possible.keys.len())
                .sum::<usize>()
                + aliases.len() * text_work(destination.len())
        });
        if !self.spend(units + sources.len() * text_work(destination.len())) {
            return Ok(());
        }
        let aliases = self.locations.entry(id.to_owned()).or_default();
        for possible in aliases.values_mut() {
            if !possible.keys.is_disjoint(&sources) {
                possible.keys.insert(destination.clone());
                if sources.contains(&possible.preferred) {
                    possible.preferred.clone_from(&destination);
                }
            }
        }
        for source in sources {
            let possible = aliases
                .entry(source.clone())
                .or_insert_with(|| Locations::single(&source));
            possible.keys.insert(destination.clone());
            possible.preferred.clone_from(&destination);
        }
        let arrived = &mut self
            .rows
            .get_mut(&destination)
            .expect("loaded destination")
            .fields;
        arrived.merge(&moved);
        arrived.current = moved.current;
        Ok(())
    }
}
