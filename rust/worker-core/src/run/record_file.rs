//! The bounded reader of one run record file, shared by the MCP service and the admission guard.
use serde::de::{Deserializer as _, MapAccess, Visitor};
use serde_json::Value;
use std::{io::Read, path::Path};

pub const MAX_RECORD_BYTES: u64 = 8 * 1024 * 1024;

/// Why a record file gave no value: it is not there (a run that vanished meanwhile), or it is
/// there and cannot be trusted (not a regular file, too large, unreadable, not JSON).
#[derive(Debug, PartialEq, Eq)]
pub enum ReadError {
    Missing,
    Invalid,
}

/// Open a regular file without following a link or blocking on a pipe.
pub fn open_record(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x00200000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(std::io::Error::other("invalid run record"));
        }
    }
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("invalid run record"));
    }
    Ok(file)
}

/// The JSON value of a record file, read within `MAX_RECORD_BYTES`.
pub fn read_json(path: &Path) -> Result<Value, ReadError> {
    serde_json::from_slice(&read_bytes(path)?).map_err(|_| ReadError::Invalid)
}

/// The bytes of a record file, for a caller that reads only part of them.
pub fn read_bytes(path: &Path) -> Result<Vec<u8>, ReadError> {
    let read = || -> std::io::Result<Vec<u8>> {
        let metadata = std::fs::symlink_metadata(path)?;
        if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES {
            return Err(std::io::Error::other("invalid run record"));
        }
        let mut bytes = Vec::new();
        open_record(path)?
            .take(MAX_RECORD_BYTES + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let bytes = read().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ReadError::Missing
        } else {
            ReadError::Invalid
        }
    })?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(ReadError::Invalid);
    }
    Ok(bytes)
}

/// The top-level `head_sha` of a record, also of one that is damaged after it.
pub fn head_sha(bytes: &[u8]) -> Option<String> {
    struct Record<'a>(&'a mut Option<String>);
    impl<'de> Visitor<'de> for Record<'_> {
        type Value = ();
        fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            out.write_str("a run record")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while let Some(key) = map.next_key::<String>()? {
                let value = map.next_value::<Value>()?;
                if key == "head_sha" {
                    *self.0 = value.as_str().map(str::to_owned);
                }
            }
            Ok(())
        }
    }
    let mut head = None;
    // The error of a damaged record comes after the fields that are whole.
    let _ = serde_json::Deserializer::from_slice(bytes).deserialize_map(Record(&mut head));
    head
}
