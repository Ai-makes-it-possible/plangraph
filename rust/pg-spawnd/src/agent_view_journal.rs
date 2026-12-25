//! The lines of the collector's journal: about a host that gave no answer, and about an
//! inventory that was written. Nothing here reaches the inventory file or the page.
use pg_worker_core::redact::redact;
use serde_json::Value;
use std::{
    io::Read,
    sync::{mpsc, Arc, Mutex, PoisonError},
    thread,
    time::Duration,
};

/// The most of a program's stderr that is kept: the redactor reads all of it or none.
const KEPT: usize = 64 * 1024;

/// The stderr of a program, taken as it comes so that the program never waits for a reader.
pub(super) struct Stderr {
    /// `None` once more came than is kept: what is left out may hold the header of a key.
    text: Arc<Mutex<Option<Vec<u8>>>>,
    ended: mpsc::Receiver<()>,
}

/// Start taking `stderr`.
pub(super) fn keep(mut stderr: impl Read + Send + 'static) -> Stderr {
    let text = Arc::new(Mutex::new(Some(Vec::new())));
    let (end, ended) = mpsc::channel::<()>();
    let held = text.clone();
    thread::spawn(move || {
        let mut buffer = [0; 4096];
        while let Ok(read @ 1..) = stderr.read(&mut buffer) {
            let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
            match held.as_mut() {
                Some(bytes) if bytes.len() + read <= KEPT => {
                    bytes.extend_from_slice(&buffer[..read]);
                }
                _ => *held = None,
            }
        }
        drop(end);
    });
    Stderr { text, ended }
}

impl Stderr {
    /// All that arrived when the pipe closed or `wait` was over, without control characters
    /// other than line ends and tabs (`wsl.exe` writes UTF-16); empty when more came than is
    /// kept.
    pub(super) fn text(&self, wait: Duration) -> String {
        let _ = self.ended.recv_timeout(wait);
        let held = self.text.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(held.as_deref().unwrap_or_default())
            .chars()
            .filter(|c| matches!(c, '\n' | '\t') || !c.is_control())
            .collect()
    }
}

/// One journal line about `host`: what happened and the last line of the text that came with
/// it. The whole text is redacted like other journal lines before that line is taken and cut
/// to 300 characters.
pub(super) fn report(host: &str, event: &str, text: &str) {
    let text = redact(text);
    match text.lines().rev().find(|line| !line.trim().is_empty()) {
        Some(line) => {
            let line: String = line.chars().take(300).collect();
            eprintln!("agents-view: {host}: {event}: {line}");
        }
        None => eprintln!("agents-view: {host}: {event}"),
    }
}

/// One line about an inventory: the hosts read, the rows and the failed sources by host.
pub(super) fn summary(data: &Value) -> String {
    let hosts: Vec<_> = data["hosts"].as_array().into_iter().flatten().collect();
    let read = hosts.iter().filter(|host| host["readable"] == true).count();
    let rows: usize = hosts
        .iter()
        .filter_map(|host| host["agents"].as_array().map(Vec::len))
        .sum();
    let mut failed = Vec::new();
    for host in &hosts {
        let name = host["host"].as_str().unwrap_or("unknown");
        for source in host["failed_sources"].as_array().into_iter().flatten() {
            let source = source["source"].as_str().unwrap_or("unknown");
            failed.push(format!("{name} {source}"));
        }
    }
    let failed = match failed.is_empty() {
        true => "none".to_owned(),
        false => failed.join(", "),
    };
    let line = format!(
        "agents-view: hosts read {read} of {}, rows {rows}, failed sources: {failed}",
        hosts.len()
    );
    // A name from a configuration may hold anything; the journal gets one line.
    line.replace(
        |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'),
        "?",
    )
}
