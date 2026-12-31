//! Select a complete checked pair and freeze the exact bytes for the child.

use super::{card, FROZEN_PREFIX};
use crate::record_file::open_record;
use pg_worker_core::run::record_io::private_temp_dir;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Deserialize, Serialize)]
pub(in crate::session::restart) struct Pair {
    pub(in crate::session::restart) handoff: PathBuf,
    pub(in crate::session::restart) card: PathBuf,
    handoff_hash: String,
    card_hash: String,
    #[serde(skip)]
    original_card_time: Option<SystemTime>,
    #[serde(skip)]
    originals: bool,
}

impl Pair {
    /// Select two verified snapshots or two verified originals from the same marker.
    pub(in crate::session::restart) fn select(marker: &Value, role: &str) -> Result<Self, String> {
        let select = || {
            let cwd = Path::new(marker["cwd"].as_str()?);
            let handoff_hash = marker["handoff_sha256"].as_str()?;
            let card_hash = marker["card_sha256"].as_str()?;
            let original_card_time = marker["card"]
                .as_str()
                .and_then(|card| checked_file(&cwd.join(card), card_hash, true))
                .map(|(_, modified)| modified);
            for (handoff, card, originals) in [
                ("handoff_snapshot", "card_snapshot", false),
                ("handoff", "card", true),
            ] {
                if let (Some(handoff), Some(card)) =
                    (marker[handoff].as_str(), marker[card].as_str())
                {
                    let pair = Self {
                        handoff: cwd.join(handoff),
                        card: cwd.join(card),
                        handoff_hash: handoff_hash.into(),
                        card_hash: card_hash.into(),
                        original_card_time,
                        originals,
                    };
                    if pair.bytes(role).is_ok() {
                        return Some(pair);
                    }
                }
            }
            None
        };
        select().ok_or_else(|| "ready pair changed or incomplete".to_owned())
    }

    /// Read and check the bytes as one input, including the card's role.
    pub(in crate::session::restart) fn bytes(
        &self,
        role: &str,
    ) -> Result<(Vec<u8>, Vec<u8>, SystemTime), String> {
        let pair = checked_file(&self.handoff, &self.handoff_hash, self.originals)
            .zip(checked_file(&self.card, &self.card_hash, self.originals))
            .filter(|(_, (bytes, _))| {
                std::str::from_utf8(bytes)
                    .is_ok_and(|text| card::matches_role(role, &self.card, text))
            })
            .map(|((handoff, _), (card, modified))| (handoff, card, modified));
        pair.ok_or_else(|| "ready pair changed or unreadable".to_owned())
    }

    /// Keep both checked bytes in a private directory unique to this launch.
    pub(in crate::session::restart) fn freeze(
        &self,
        state: &Path,
        role: &str,
    ) -> Result<(Self, tempfile::TempDir), String> {
        let (handoff, card, card_time) = self.bytes(role)?;
        let card_time = self
            .original_card_time
            .map_or(SystemTime::UNIX_EPOCH, |old| old.min(card_time));
        let save = || -> std::io::Result<_> {
            let dir = private_temp_dir(&state.join("launch"), FROZEN_PREFIX, "")?;
            if !crate::session::paths::basename(role) {
                return Err(ErrorKind::InvalidInput.into());
            }
            let handoff_path = dir.path().join(format!("{role}.md"));
            let card_path = handoff_path.with_extension("card.md");
            for (path, bytes) in [(&handoff_path, handoff), (&card_path, card)] {
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(path)?;
                file.write_all(&bytes)?;
                if path == &card_path {
                    file.set_modified(card_time)?;
                }
            }
            Ok((
                Self {
                    handoff: handoff_path,
                    card: card_path,
                    handoff_hash: self.handoff_hash.clone(),
                    card_hash: self.card_hash.clone(),
                    original_card_time: None,
                    originals: false,
                },
                dir,
            ))
        };
        save().map_err(|error| format!("ready pair unwritable: {error}"))
    }
}

/// Read the timestamp from the same verified file as its bytes.
fn checked_file(path: &Path, want: &str, original: bool) -> Option<(Vec<u8>, SystemTime)> {
    // The marker producer permits symlink originals. Resolve before the regular, no-follow open.
    let target = if original {
        fs::canonicalize(path).ok()?
    } else {
        path.to_owned()
    };
    let mut bytes = Vec::new();
    let mut file = open_record(&target).ok()?;
    file.read_to_end(&mut bytes).ok()?;
    let modified = file.metadata().ok()?.modified().ok()?;
    (format!("{:x}", Sha256::digest(&bytes)) == want).then_some((bytes, modified))
}
