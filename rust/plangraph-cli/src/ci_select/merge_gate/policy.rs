//! Project the release's native CI selection and literal door policy before deciding.

use pg_worker_core::gate_path_tables::{is_evidence_text, normalize_path, DoorPaths};
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeSet;

use super::facts::{strings, unique};
use crate::ci_select::{gate, preflight, selection};

const DOORS: &str = include_str!("../../../../../tools/ci_commit_gate.py");

/// Immutable inputs used by the decision at the CI and protected-path stages.
pub(super) struct Policy {
    pub(super) required: BTreeSet<&'static str>,
    pub(super) supplemental: Option<Regex>,
    doors: Option<DoorPaths>,
}

impl Policy {
    /// Build the checkout-independent policy from the installed release's sources.
    pub(super) fn release(paths: &Value) -> Option<Self> {
        Self::build(
            paths,
            &gate::ALWAYS,
            &selection::SUITES,
            selection::select,
            &preflight::merge_path_policy(),
            DOORS,
        )
    }

    /// Build the floor from literal and normalized paths, falling back to full selection
    /// for unusable path evidence. Invalid door authority is observed at the path stage.
    pub(super) fn build(
        paths: &Value,
        always: &[&'static str],
        suites: &[&'static str; 7],
        select: fn(&[String]) -> [bool; 8],
        supplemental: &str,
        doors: &str,
    ) -> Option<Self> {
        if always.is_empty()
            || [always, suites]
                .into_iter()
                .any(|names| !unique(names) || !names.iter().all(|name| is_evidence_text(name)))
        {
            return None;
        }
        let paths = strings(paths)
            .and_then(|literal| {
                let normalized: Vec<_> = literal
                    .iter()
                    .map(|path| normalize_path(path))
                    .collect::<Option<_>>()?;
                Some(
                    literal
                        .into_iter()
                        .map(str::to_owned)
                        .chain(normalized)
                        .collect::<Vec<_>>(),
                )
            })
            .unwrap_or_default();
        let selected = select(&paths);
        if selected[7] && !selected[..7].iter().all(|&suite| suite) {
            return None;
        }
        let required = ["ci-gate", "select"]
            .into_iter()
            .chain(always.iter().copied())
            .chain(
                suites
                    .iter()
                    .copied()
                    .zip(selected)
                    .filter_map(|(suite, enabled)| enabled.then_some(suite)),
            )
            .collect();
        Some(Self {
            required,
            supplemental: Some(Regex::new(&format!(r"\A(?:{supplemental})\z")).ok()?),
            doors: DoorPaths::read(doors).ok(),
        })
    }

    /// Treat a path as protected whenever either part of path authority is unavailable.
    pub(super) fn protects(&self, path: &str) -> bool {
        self.doors.as_ref().is_none_or(|doors| doors.matches(path))
            || self
                .supplemental
                .as_ref()
                .is_none_or(|matcher| matcher.is_match(path))
    }
}
