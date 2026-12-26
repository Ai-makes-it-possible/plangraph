#![cfg(unix)]
//! Receipts require one complete user frame after the exact transcript boundary.

use pg_session_resume::transcript::{user_frame, Transcript};
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::Write;

const PROMPT: &str = "Fix the bug.\r\n\n";

/// Join whole messages before comparing the prompt, including trailing bytes.
#[test]
fn multipart_message_quoting_the_findings_is_not_a_receipt() {
    let user = |content| json!({"type":"user", "message":{"role":"user", "content":content}});
    let exact = user(json!([
        {"type":"text", "text":"Fix the "},
        {"type":"text", "text":"bug.\r\n\n"}
    ]));
    let quote = user(json!([
        {"type":"text", "text":"Reviewer quote:"},
        {"type":"text", "text":PROMPT}
    ]));
    assert!(user_frame(exact.to_string().as_bytes(), PROMPT));
    assert!(!user_frame(quote.to_string().as_bytes(), PROMPT));
    assert!(!user_frame(
        user(json!(PROMPT.trim_end())).to_string().as_bytes(),
        PROMPT
    ));
}

/// Assistant, tool and metadata text cannot supply a user receipt.
#[test]
fn tool_result_and_assistant_quote_are_not_receipts() {
    let frames = [
        json!({"type":"user", "message":{"role":"user","content":[{"type":"tool_result","text":PROMPT}]}}),
        json!({"type":"assistant", "message":{"role":"assistant","content":PROMPT}}),
        json!({"type":"response_item", "payload":{"type":"function_call_output","role":"user","output":PROMPT}}),
        json!({"type":"response_item", "payload":{"type":"message","role":"assistant","content":[{"type":"input_text","text":PROMPT}]}}),
        json!({"type":"user", "isMeta":true, "message":{"role":"user","content":PROMPT}}),
    ];
    for frame in frames {
        assert!(!user_frame(frame.to_string().as_bytes(), PROMPT), "{frame}");
    }
    let codex = json!({"type":"response_item", "payload":{"type":"message","role":"user","content":[
        {"type":"input_text","text":"Fix the bug."}, {"type":"input_text","text":"\r\n\n"}]}});
    assert!(user_frame(codex.to_string().as_bytes(), PROMPT));
}

/// Ignore pre-claim events, incomplete frames and a replacement transcript.
#[test]
fn transcript_cursor_requires_a_complete_new_frame_in_the_same_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    let frame = json!({"type":"event_msg", "payload":{"type":"user_message", "message":PROMPT}});
    fs::write(&path, format!("{frame}\n{{")).unwrap();
    let (transcript, offset) = Transcript::capture(&path).unwrap();
    assert!(!transcript.has_receipt(offset, PROMPT).unwrap());
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    write!(file, "}}\n{frame}").unwrap();
    assert!(
        !transcript.has_receipt(offset, PROMPT).unwrap(),
        "partial JSONL frame"
    );
    writeln!(file).unwrap();
    assert!(transcript.has_receipt(offset, PROMPT).unwrap());
    fs::rename(&path, dir.path().join("old.jsonl")).unwrap();
    fs::write(&path, format!("{frame}\n{frame}\n")).unwrap();
    assert!(
        transcript.has_receipt(offset, PROMPT).is_err(),
        "replacement is not the claimed transcript"
    );
}

/// A newline-terminated history leaves the first newly appended event eligible.
#[test]
fn first_event_after_complete_history_is_a_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    std::fs::write(&path, "{}\n").unwrap();
    let (transcript, offset) = Transcript::capture(&path).unwrap();
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(
        file,
        "{}",
        serde_json::json!({"type":"user","message":{"role":"user","content":"exact"}})
    )
    .unwrap();
    assert!(transcript.has_receipt(offset, "exact").unwrap());
}

/// A FIFO is refused even without a peer to open its write end.
#[cfg(target_os = "linux")]
#[test]
fn a_fifo_cannot_block_transcript_capture_or_receipt_reads() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("transcript.jsonl");
    fs::write(&path, "").unwrap();
    let (transcript, offset) = Transcript::capture(&path).unwrap();
    fs::remove_file(&path).unwrap();
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: the pathname is NUL-terminated and in the test's temporary directory.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert_eq!(
        Transcript::capture(&path).unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
    assert_eq!(
        transcript.has_receipt(offset, "exact").unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
}
