//! Delivery receipts shared by the release and pipeline alarms.

use std::{collections::BTreeMap, fs, io, path::PathBuf};

/// Alerts already delivered, so that each fault is reported once and again after it ends.
pub(super) struct Alerts<'a> {
    path: PathBuf,
    sent: BTreeMap<String, String>,
    send: &'a dyn Fn(&str) -> bool,
}

impl Alerts<'_> {
    /// Load the delivery keys committed by earlier releases.
    pub(super) fn load(path: PathBuf, send: &dyn Fn(&str) -> bool) -> Alerts<'_> {
        let sent = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Alerts { path, sent, send }
    }

    /// Log every time; deliver when `key` is new for this kind, and retry until delivered.
    pub(super) fn raise(&mut self, kind: &str, key: &str, message: &str) {
        eprintln!("live-page: warning: {message}");
        let send = self.send;
        self.once(kind, key, || send(message));
    }

    /// Record a successful delivery before another release can inspect the same fault.
    pub(super) fn once(&mut self, kind: &str, key: &str, send: impl FnOnce() -> bool) {
        if self.sent.get(kind).is_none_or(|sent| sent != key) && send() {
            self.sent.insert(kind.into(), key.into());
            self.save();
        }
    }

    /// Forget a recovered release warning.
    pub(super) fn clear(&mut self, kind: &str) {
        if self.sent.remove(kind).is_some() {
            self.save();
        }
    }

    /// Commit delivered keys together in a private, atomic file.
    fn save(&self) {
        let saved = serde_json::to_vec(&self.sent)
            .map_err(io::Error::other)
            .and_then(|bytes| crate::atomic::write(&self.path, &bytes));
        if let Err(error) = saved {
            eprintln!("live-page: cannot record the alert ({})", error.kind());
        }
    }
}
