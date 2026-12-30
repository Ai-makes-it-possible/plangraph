//! Bounded, private state for resuming a host scan.
use super::{Cursor, Walk};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use pg_worker_core::run::{record_file::open_record, record_io::atomic_write_private};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{self, Read},
    path::{Path, PathBuf},
};

pub(super) const MAX_CURSORS: usize = 2048;
pub(super) const MAX_MESSAGES: usize = 32_768;
const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_OFFER_BYTES: u64 = 256 * 1024;

/// An encoded native path, retained only on the host that discovered it.
#[derive(Clone, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub(super) struct LocalPath(#[serde(with = "native_path")] PathBuf);

impl LocalPath {
    /// Bound path storage before adding it to the persisted frontier.
    pub(super) fn new(path: PathBuf) -> io::Result<Self> {
        #[cfg(windows)]
        let bytes = {
            use std::os::windows::ffi::OsStrExt;
            path.as_os_str().encode_wide().count() * 2
        };
        #[cfg(not(windows))]
        let bytes = path.as_os_str().len();
        if bytes > 2048 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self(path))
    }

    /// Borrow the native path for filesystem operations.
    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    /// Yield the native path from its private representation.
    pub(super) fn into_path(self) -> PathBuf {
        self.0
    }
}

mod native_path {
    use super::*;
    use serde::{Deserializer, Serializer};
    use std::{ffi::OsString, path::Path};

    /// Encode Unix bytes or Windows UTF-16 units without a lossy string conversion.
    pub(super) fn serialize<S: Serializer>(path: &Path, out: S) -> Result<S::Ok, S::Error> {
        #[cfg(windows)]
        let raw: Vec<u8> = {
            use std::os::windows::ffi::OsStrExt;
            path.as_os_str()
                .encode_wide()
                .flat_map(u16::to_le_bytes)
                .collect()
        };
        #[cfg(not(windows))]
        let raw = path.as_os_str().as_encoded_bytes();
        out.serialize_str(&URL_SAFE_NO_PAD.encode(raw))
    }

    /// Restore native paths only after decoding and validating their lengths.
    pub(super) fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<PathBuf, D::Error> {
        use serde::de::Error;
        let encoded = String::deserialize(input)?;
        if encoded.len() > 8192 {
            return Err(D::Error::custom("checkpoint path exceeds its limit"));
        }
        let raw = URL_SAFE_NO_PAD.decode(encoded).map_err(D::Error::custom)?;
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(raw)
        };
        #[cfg(windows)]
        let path = {
            use std::os::windows::ffi::OsStringExt;
            if raw.len() % 2 != 0 {
                return Err(D::Error::custom("incomplete checkpoint path code unit"));
            }
            let units: Vec<_> = raw
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect();
            OsString::from_wide(&units)
        };
        #[cfg(not(any(unix, windows)))]
        let path = OsString::from(String::from_utf8(raw).map_err(D::Error::custom)?);
        LocalPath::new(PathBuf::from(path))
            .map(LocalPath::into_path)
            .map_err(D::Error::custom)
    }
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Checkpoint {
    pub(super) frontier: [Walk; 2],
    pub(super) transcripts: BTreeMap<LocalPath, Cursor>,
}

pub(super) struct Loaded {
    pub(super) state: Checkpoint,
    pub(super) encoded: Vec<u8>,
    pub(super) rebuilt: bool,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Offer {
    pub(crate) revision: String,
    pub(crate) sequence: u64,
}

impl Checkpoint {
    /// Read the bounded checkpoint, rebuilding derived state on invalid encoding.
    pub(super) fn load(path: &Path) -> io::Result<Loaded> {
        let Some(encoded) = read_bounded(path, MAX_BYTES)? else {
            return Ok(Loaded {
                state: Self::default(),
                encoded: Vec::new(),
                rebuilt: false,
            });
        };
        if encoded.len() as u64 <= MAX_BYTES {
            if let Ok(state) = serde_json::from_slice::<Self>(&encoded) {
                if state.transcripts.len() <= MAX_CURSORS && state.message_count() <= MAX_MESSAGES {
                    return Ok(Loaded {
                        state,
                        encoded,
                        rebuilt: false,
                    });
                }
            }
        }
        Ok(Loaded {
            state: Self::default(),
            encoded: Vec::new(),
            rebuilt: true,
        })
    }

    /// Count retained usage identities before assigning the next scan its remaining budget.
    pub(super) fn message_count(&self) -> usize {
        self.transcripts
            .values()
            .map(|cursor| cursor.claude_usage.len())
            .sum()
    }

    /// Avoid syncing an unchanged cursor file alongside the frequently rotated offer ledger.
    pub(super) fn save(&self, path: &Path, previous: &[u8]) -> io::Result<()> {
        let bytes = encode(self, MAX_BYTES)?;
        if bytes == previous {
            return Ok(());
        }
        atomic_write_private(path, &bytes)
    }
}

/// Read the small replay ledger independently of transcript offsets and message identities.
pub(super) fn load_offers(path: &Path) -> io::Result<(BTreeMap<String, Offer>, bool)> {
    let Some(bytes) = read_bounded(path, MAX_OFFER_BYTES)? else {
        return Ok((BTreeMap::new(), false));
    };
    if bytes.len() as u64 <= MAX_OFFER_BYTES {
        if let Ok(offers) = serde_json::from_slice::<BTreeMap<String, Offer>>(&bytes) {
            if offers.len() <= MAX_CURSORS {
                return Ok((offers, false));
            }
        }
    }
    Ok((BTreeMap::new(), true))
}

/// Save offer rotation without rewriting any transcript-derived state.
pub(super) fn save_offers(path: &Path, offers: &BTreeMap<String, Offer>) -> io::Result<()> {
    atomic_write_private(path, &encode(offers, MAX_OFFER_BYTES)?)
}

/// Distinguish a missing checkpoint from filesystem errors and oversize contents.
fn read_bounded(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match open_record(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data)?;
    Ok(Some(data))
}

/// Encode only a complete state version within its configured size limit.
fn encode(state: &impl Serialize, limit: u64) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec(state)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other(
            "harness checkpoint exceeds its size limit",
        ));
    }
    Ok(bytes)
}
