//! What the collector's journal says about a host that gave no answer. Nothing here reaches
//! the inventory file or the page.
use pg_worker_core::redact::redact;
use std::{
    io::{BufRead, BufReader, Read},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// Take the lines of `stderr` as they come, so that the remote program never waits for a reader.
pub(super) fn lines(stderr: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

/// The last line that says something of those that arrive within `wait`, without control
/// characters (`wsl.exe` writes UTF-16). A process that keeps the pipe open costs only `wait`.
pub(super) fn last_line(lines: &mpsc::Receiver<Vec<u8>>, wait: Duration) -> String {
    let deadline = Instant::now() + wait;
    let mut last = String::new();
    while let Ok(bytes) = lines.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        let text: String = String::from_utf8_lossy(&bytes)
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        if !text.trim().is_empty() {
            last = text;
        }
    }
    last
}

/// One journal line about `host`: what happened and, redacted like other journal lines and
/// then cut to 300 characters, the text that came with it.
pub(super) fn report(host: &str, event: &str, text: &str) {
    let text: String = redact(text).chars().take(300).collect();
    eprintln!("agents-view: {host}: {event}: {text}");
}
