//! Open an owner-only credential and keep its descriptor bound to its identity.
use super::record_file::open_record;
use std::{
    fs::{File, Metadata},
    io::Read,
    path::Path,
};

pub struct PrivateCredential {
    file: File,
    identity: String,
}

impl PrivateCredential {
    /// Open a regular credential owned by the effective user, without following the final link.
    pub fn open(path: &Path) -> Option<Self> {
        let file = open_record(path).ok()?;
        let identity = private_identity(&file.metadata().ok()?)?;
        Some(Self { file, identity })
    }

    /// Identify the opened file without exposing its pathname or contents.
    pub fn identity(&self) -> &str {
        &self.identity
    }

    /// Read the validated descriptor and refuse a change in access during the read.
    pub fn read_text(mut self) -> Option<String> {
        let mut text = String::new();
        self.file.read_to_string(&mut text).ok()?;
        private_identity(&self.file.metadata().ok()?)?;
        Some(text)
    }

    /// Hand the validated descriptor to a reader that needs a file handle.
    pub fn into_file(self) -> File {
        self.file
    }
}

/// Require the same owner-only mode on every credential descriptor read.
#[cfg(unix)]
fn private_identity(metadata: &Metadata) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o577 != 0o400 {
        return None;
    }
    Some(format!("{}:{}", metadata.dev(), metadata.ino()))
}

/// Refuse when owner-only access cannot be established.
#[cfg(not(unix))]
fn private_identity(_metadata: &Metadata) -> Option<String> {
    None
}
