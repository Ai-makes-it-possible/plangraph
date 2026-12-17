//! Persist attempt identities for an exact split review group.
use super::Attempt;
use crate::{errors::ToolError, placement::parameter};
use pg_worker_core::run::{record::valid_run_id, record_io::atomic_write_private};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize)]
pub(super) struct Saved {
    pub(super) attempts: Vec<Vec<Attempt>>,
}

impl Saved {
    pub(super) fn load(path: &Path, total: usize) -> Result<Self, ToolError> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let saved: Self = serde_json::from_slice(&bytes)
                    .map_err(|_| parameter("review part state is unreadable"))?;
                if saved.attempts.len() != total
                    || !saved
                        .attempts
                        .iter()
                        .flatten()
                        .all(|attempt| valid_run_id(&attempt.id))
                {
                    return Err(parameter("review part state differs from manifest"));
                }
                Ok(saved)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                attempts: vec![vec![]; total],
            }),
            Err(_) => Err(parameter("review part state is unavailable")),
        }
    }

    pub(super) fn save(&self, path: &Path) -> Result<(), ToolError> {
        atomic_write_private(
            path,
            &serde_json::to_vec(self).expect("review attempt state serializes"),
        )
        .map_err(|_| parameter("could not save review part attempts"))
    }
}
