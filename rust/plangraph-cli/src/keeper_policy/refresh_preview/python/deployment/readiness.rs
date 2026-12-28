//! Share the current deployment projection between eligibility and ready JSON totals.
use super::super::deployment_graph::REQUIREMENT_EDGES;
use super::{installed, select, Object, Python, Result};
use crate::keeper_policy::refresh_preview::deployment_graph::Requirements;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

pub(in super::super) const DEPLOYED: &str = "WITH deployed AS MATERIALIZED (
    SELECT key FROM keeper_current_deployment WHERE disposition='deployed'
)";

#[derive(Clone, Copy, Default)]
struct Counts {
    total: usize,
    deployed: usize,
}

#[derive(Default)]
pub(in super::super) struct CompletionCounts(HashMap<(Option<String>, Option<String>), Counts>);

impl CompletionCounts {
    pub(in super::super) fn add(
        &mut self,
        project: String,
        owner: Option<String>,
        total: usize,
        deployed: usize,
    ) {
        for project in [None, Some(project)] {
            for owner in std::iter::once(None).chain(owner.clone().map(Some)) {
                let entry = self.0.entry((project.clone(), owner)).or_default();
                entry.total += total;
                entry.deployed += deployed;
            }
        }
    }

    pub(in super::super) fn scoped(
        &self,
        project: Option<String>,
        owner: Option<String>,
        scope: Option<Vec<String>>,
    ) -> Value {
        let projects = match scope {
            Some(scope) => scope
                .into_iter()
                .filter(|allowed| project.as_ref().is_none_or(|project| project == allowed))
                .map(Some)
                .collect::<BTreeSet<_>>(),
            None => [project].into_iter().collect(),
        };
        let mut total = Counts::default();
        for project in projects {
            if let Some(entry) = self.0.get(&(project, owner.clone())) {
                total.total += entry.total;
                total.deployed += entry.deployed;
            }
        }
        json!({
            "done": total.total - total.deployed,
            "deployed": total.deployed,
            "completed": total.total
        })
    }
}

pub(super) struct ReadyFacts {
    pub(super) all: Arc<Requirements>,
    unmet: Arc<Requirements>,
    pub(super) completed: CompletionCounts,
}

#[derive(Deserialize)]
struct Rows {
    edges: Vec<(String, String, bool)>,
    completed: Vec<(String, Option<String>, usize, usize)>,
}

impl ReadyFacts {
    fn load(py: &Python, store: &Object<'_>) -> Result<Self> {
        let (deployed, edges) = if installed(py, store)? {
            (
                DEPLOYED,
                format!(
                    "SELECT COALESCE(jsonb_agg(jsonb_build_array(e.src,e.dst,d.key IS NULL)), '[]')
                     FROM {REQUIREMENT_EDGES} LEFT JOIN deployed d ON d.key=e.dst"
                ),
            )
        } else {
            (
                "WITH deployed AS (SELECT key FROM items WHERE FALSE)",
                "SELECT '[]'::jsonb".to_owned(),
            )
        };
        let rows: Rows = select(py, store, &format!(
            "{deployed}
             SELECT jsonb_build_object(
                 'edges', ({edges}),
                 'completed', (SELECT COALESCE(jsonb_agg(jsonb_build_array(project,owner,total,deployed)), '[]')
                     FROM (SELECT i.project,i.owner,count(*) total,count(d.key) deployed
                           FROM items i LEFT JOIN deployed d USING (key)
                           WHERE i.state='done' GROUP BY i.project,i.owner) counts)
             )::text"
        ), &[])?;
        let mut all = Requirements::new();
        let mut unmet = Requirements::new();
        let mut completed = CompletionCounts::default();
        for (src, dst, blocked) in rows.edges {
            if blocked {
                unmet.entry(src.clone()).or_default().insert(dst.clone());
            }
            all.entry(src).or_default().insert(dst);
        }
        for (project, owner, total, deployed) in rows.completed {
            completed.add(project, owner, total, deployed);
        }
        Ok(Self {
            all: Arc::new(all),
            unmet: Arc::new(unmet),
            completed,
        })
    }
}

struct ReadyRead {
    store: usize,
    facts: Option<ReadyFacts>,
}

thread_local! {
    static DIRECT: RefCell<Option<ReadyRead>> = const { RefCell::new(None) };
}

/// Carry direct facts through the authenticated ready builder and its JSON decorator.
pub(super) struct ReadyScope(Option<ReadyRead>);

impl ReadyScope {
    pub(super) fn enter(store: &Object<'_>) -> Self {
        Self(DIRECT.replace(Some(ReadyRead {
            store: store.value as usize,
            facts: None,
        })))
    }

    pub(super) fn finish(self, py: &Python, store: &Object<'_>) -> Result<ReadyFacts> {
        let facts = DIRECT.with_borrow_mut(|read| read.as_mut().and_then(|read| read.facts.take()));
        facts.map_or_else(|| ReadyFacts::load(py, store), Ok)
    }
}

impl Drop for ReadyScope {
    fn drop(&mut self) {
        DIRECT.replace(self.0.take());
    }
}

/// Load direct JSON readiness facts after the Store has checked the principal.
pub(in super::super) fn ready_requirements(
    py: &Python,
    store: &Object<'_>,
) -> Result<Option<Arc<Requirements>>> {
    let active = DIRECT.with_borrow(|read| {
        let read = read
            .as_ref()
            .filter(|read| read.store == store.value as usize)?;
        Some(read.facts.as_ref().map(|facts| Arc::clone(&facts.unmet)))
    });
    match active {
        None => Ok(None),
        Some(Some(unmet)) => Ok(Some(unmet)),
        Some(None) => {
            let facts = ReadyFacts::load(py, store)?;
            let unmet = Arc::clone(&facts.unmet);
            DIRECT.with_borrow_mut(|read| {
                if let Some(read) = read {
                    read.facts = Some(facts);
                }
            });
            Ok(Some(unmet))
        }
    }
}
