//! Checked result client for an invocation holding an inherited broker connection.
#[cfg(unix)]
use crate::{review_split::digest, review_text::known_identity};
#[cfg(unix)]
use serde_json::json;
use serde_json::Value;
#[cfg(unix)]
use std::{
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    time::{Duration, Instant},
};

const HANDLE: &str = "PLANGRAPH_RESULT_HANDLE";
#[cfg(unix)]
const MAX_HEADER: usize = 16 * 1024;
#[cfg(unix)]
const MAX_RESULT: usize = 16 * 1024 * 1024;

#[cfg(unix)]
static CHANNEL: std::sync::Mutex<Option<UnixStream>> = std::sync::Mutex::new(None);

/// Whether this invocation received a connected private result broker.
#[cfg(unix)]
pub fn has_result_handle() -> bool {
    CHANNEL.lock().is_ok_and(|channel| channel.is_some())
}

/// At single-threaded process startup, take the one explicitly inherited connection.
pub fn take_result_handle() {
    let handle = std::env::var_os(HANDLE);
    std::env::remove_var(HANDLE);
    #[cfg(unix)]
    if handle.as_deref() == Some(std::ffi::OsStr::new("3")) {
        use std::os::fd::FromRawFd;
        // The launcher passes only fd 3. Validate that it is a connected Unix stream
        // before taking ownership, and prevent inheritance by any later subprocess.
        let fd = 3;
        // SAFETY: fcntl and getsockopt borrow the numeric descriptor. from_raw_fd
        // takes ownership only after validating the descriptor passed at startup.
        let stream = unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags == -1 {
                return;
            }
            let mut kind: libc::c_int = 0;
            let mut len = std::mem::size_of_val(&kind) as libc::socklen_t;
            if libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_TYPE,
                (&mut kind as *mut libc::c_int).cast(),
                &mut len,
            ) != 0
                || kind != libc::SOCK_STREAM
            {
                return;
            }
            let mut address: libc::sockaddr_storage = std::mem::zeroed();
            len = std::mem::size_of_val(&address) as libc::socklen_t;
            if libc::getpeername(
                fd,
                (&mut address as *mut libc::sockaddr_storage).cast(),
                &mut len,
            ) != 0
                || libc::c_int::from(address.ss_family) != libc::AF_UNIX
            {
                return;
            }
            if libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) == -1 {
                return;
            }
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags == -1 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) == -1 {
                return;
            }
            UnixStream::from_raw_fd(fd)
        };
        if let Ok(mut channel) = CHANNEL.lock() {
            *channel = Some(stream);
        }
    }
    #[cfg(not(unix))]
    drop(handle);
}

/// Fetch a full checked result over the invocation's private channel.
pub fn checked_review(run: &str, item: &str, head: &str) -> Result<Value, String> {
    use crate::run::record::{normalize_item_key, valid_item_key, valid_run_id};
    if !valid_run_id(run)
        || !valid_item_key(item)
        || normalize_item_key(item) != item
        || !crate::lane_delete::valid_sha(head)
    {
        return Err("invalid checked review scope".into());
    }
    #[cfg(unix)]
    {
        let mut channel = CHANNEL
            .lock()
            .map_err(|_| "checked result channel failed")?;
        let stream = channel.as_mut().ok_or("checked result grant unavailable")?;
        let mut exchange_stream = Timed {
            stream,
            deadline: Instant::now() + Duration::from_secs(30),
        };
        let result = exchange(&mut exchange_stream, run, item, head);
        if result.is_err() {
            *channel = None;
        }
        result
    }
    #[cfg(not(unix))]
    Err("checked result grant unavailable on this platform".into())
}

#[cfg(unix)]
struct Timed<'a> {
    stream: &'a mut UnixStream,
    deadline: Instant,
}

#[cfg(unix)]
impl Timed<'_> {
    /// Keep the complete frame exchange within one absolute deadline.
    fn ready(&mut self, events: libc::c_short) -> io::Result<()> {
        let mut descriptor = libc::pollfd {
            fd: self.stream.as_raw_fd(),
            events,
            revents: 0,
        };
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            // SAFETY: descriptor refers to one initialized pollfd valid for this call.
            let result =
                unsafe { libc::poll(&mut descriptor, 1, remaining.as_millis().max(1) as _) };
            match result {
                0 => return Err(io::ErrorKind::TimedOut.into()),
                -1 => {
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::Interrupted {
                        return Err(error);
                    }
                }
                _ => return Ok(()),
            }
        }
    }
}

#[cfg(unix)]
impl Read for Timed<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            self.ready(libc::POLLIN)?;
            match self.stream.read(buffer) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                result => return result,
            }
        }
    }
}

#[cfg(unix)]
impl Write for Timed<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        loop {
            self.ready(libc::POLLOUT)?;
            match self.stream.write(buffer) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                result => return result,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// Validate the exact body, answer and caller scope before handing evidence to a gate.
#[cfg(unix)]
fn exchange(
    stream: &mut (impl Read + Write),
    run: &str,
    item: &str,
    head: &str,
) -> Result<Value, String> {
    let request = serde_json::to_vec(&json!({
        "version":1, "run_id":run, "kind":"review", "item_key":item, "head":head
    }))
    .map_err(|_| "checked result request could not be encoded")?;
    let unavailable = |_| "checked result transport unavailable";
    stream
        .write_all(&(request.len() as u32).to_be_bytes())
        .map_err(unavailable)?;
    stream.write_all(&request).map_err(unavailable)?;
    stream.flush().map_err(unavailable)?;
    let mut length = [0; 4];
    stream.read_exact(&mut length).map_err(unavailable)?;
    let header_len = u32::from_be_bytes(length) as usize;
    if !(1..=MAX_HEADER).contains(&header_len) {
        return Err("invalid checked result reply size".into());
    }
    let mut header = vec![0; header_len];
    stream.read_exact(&mut header).map_err(unavailable)?;
    let header: Value =
        serde_json::from_slice(&header).map_err(|_| "invalid checked result reply")?;
    let invalid = "checked result reply did not match requested evidence";
    let length = header["byte_length"].as_u64().ok_or(invalid)?;
    if !(1..=MAX_RESULT as u64).contains(&length)
        || header["version"] != 1
        || header["complete"] != true
        || header["status"] != "completed"
        || header["report_type"] != "review"
        || header["run_id"] != run
    {
        return Err(invalid.into());
    }
    let mut bytes = vec![0; length as usize];
    stream.read_exact(&mut bytes).map_err(unavailable)?;
    if header["digest"] != digest(&bytes) {
        return Err(invalid.into());
    }
    let mut result: Value = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
    let answer = result["answer"].as_str().ok_or(invalid)?;
    if result["version"] != 1
        || result["run_id"] != run
        || result["head"] != head
        || !result["item_keys"]
            .as_array()
            .is_some_and(|keys| keys.iter().any(|key| key == item))
        || !result["repository"].as_str().is_some_and(known_identity)
        || !result["owner"].as_str().is_some_and(known_identity)
        || !header.get("generation").is_some_and(valid_generation)
        || !result.get("generation").is_some_and(valid_generation)
        || !result["base"]
            .as_str()
            .is_some_and(crate::lane_delete::valid_sha)
        || result["base"] == head
        || !result["diff_digest"].as_str().is_some_and(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
        || !result
            .get("part")
            .is_some_and(|part| part.is_null() || part.is_object())
        || !matches!(
            result["verdict"].as_str(),
            Some("PASS" | "FAIL" | "REQUEST_CHANGES")
        )
        || result["owner"] != header["owner"]
        || result["generation"] != header["generation"]
        || result["attempt"] != header["attempt"]["attempt_id"]
        || result["attempt"]
            .as_u64()
            .is_none_or(|attempt| attempt == 0)
        || result["answer_bytes"] != answer.len()
        || result["answer_digest"] != digest(answer.as_bytes())
        || !matches!(
            result["witness"]["kind"].as_str(),
            Some(
                "cli_reported"
                    | "response-side-gateway-call-log"
                    | "native_harness"
                    | "codex_session"
            )
        )
        || !matches!(
            result["witness"]["finish_reason"].as_str(),
            Some("stop" | "end_turn")
        )
        || result["witness"]["family"]
            .as_str()
            .is_none_or(|value| !known_identity(value))
        || result["witness"]["model"]
            .as_str()
            .is_none_or(|value| !known_identity(value))
    {
        return Err(invalid.into());
    }
    result["artifact_digest"] = header["digest"].clone();
    Ok(result)
}

#[cfg(unix)]
/// Require an explicit generation, including null for pre-dispatch records.
fn valid_generation(value: &Value) -> bool {
    value.is_null() || value.is_u64()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    struct Exchange {
        reply: io::Cursor<Vec<u8>>,
        request: Vec<u8>,
    }

    impl Read for Exchange {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.reply.read(bytes)
        }
    }

    impl Write for Exchange {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.request.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Read a complete answer only for the requested item, head and owner reply attempt.
    #[test]
    fn checked_review_frame_requires_exact_scope_and_attempt() {
        let current = "a".repeat(40);
        for (attempt, item, corrupt, valid, kind) in [
            (2, "demo:RESULT", false, true, "native_harness"),
            (2, "demo:RESULT", false, true, "codex_session"),
            (1, "demo:RESULT", false, false, "native_harness"),
            (2, "demo:OTHER", false, false, "native_harness"),
            (2, "demo:RESULT", true, false, "native_harness"),
        ] {
            let body = serde_json::to_vec(&json!({
                "version":1,"run_id":"run-result","owner":"worker","attempt":2,
                "repository":"demo","item_keys":[item],"head":current,"generation":null,
                "base":"b".repeat(40),"diff_digest":"c".repeat(64),"part":null,"verdict":"PASS",
                "answer":"PASS","answer_bytes":4,"answer_digest":digest(b"PASS"),
                "witness":{"kind":kind,"family":"anthropic","model":"fixture","finish_reason":"stop"}
            })).unwrap();
            let header = serde_json::to_vec(&json!({
                "version":1,"run_id":"run-result","owner":"worker","attempt":{"attempt_id":attempt},"generation":null,
                "digest":if corrupt { String::new() } else { digest(&body) },"byte_length":body.len(),
                "complete":true,"status":"completed","report_type":"review"
            })).unwrap();
            let mut frame = (header.len() as u32).to_be_bytes().to_vec();
            frame.extend_from_slice(&header);
            frame.extend_from_slice(&body);
            let mut stream = Exchange {
                reply: io::Cursor::new(frame),
                request: Vec::new(),
            };
            let result = exchange(&mut stream, "run-result", "demo:RESULT", &current);
            assert_eq!(result.is_ok(), valid);
            let request: Value = serde_json::from_slice(&stream.request[4..]).unwrap();
            assert_eq!(request["run_id"], "run-result");
            assert_eq!(request["item_key"], "demo:RESULT");
        }
    }

    /// Refuse placeholders, empty identities and omitted generations in a complete frame.
    #[test]
    fn rejects_incomplete_checked_identity() {
        let mut witness = serde_json::json!({"kind":"cli_reported","model":" Unknown ","family":"muse","finish_reason":"stop"});
        let head = "a".repeat(40);
        let mut artifact = serde_json::json!({
            "version":1,"owner":"worker","run_id":"run-seat","repository":"repo","generation":null,
            "attempt":1,"base":"b".repeat(40),"head":head,"part":null,"diff_digest":"c".repeat(64),
            "verdict":"PASS","item_keys":["demo:ITEM"],"witness":witness,"answer":"PASS",
            "answer_bytes":4,"answer_digest":digest(b"PASS")
        });
        for (owner, generation) in [("worker", true), ("", true), ("worker", false)] {
            artifact["owner"] = serde_json::json!(owner);
            if owner.is_empty() || !generation {
                witness["model"] = serde_json::json!("fixture");
                artifact["witness"] = witness.clone();
            }
            let mut header = serde_json::json!({"version":1,"owner":owner,"run_id":"run-seat",
                "generation":null,"attempt":{"attempt_id":1},"complete":true,"status":"completed","report_type":"review"});
            if !generation {
                header.as_object_mut().unwrap().remove("generation");
                artifact.as_object_mut().unwrap().remove("generation");
            }
            let body = serde_json::to_vec(&artifact).unwrap();
            header["digest"] = serde_json::json!(digest(&body));
            header["byte_length"] = serde_json::json!(body.len());
            let header = serde_json::to_vec(&header).unwrap();
            let mut frame = (header.len() as u32).to_be_bytes().to_vec();
            frame.extend(header);
            frame.extend(body);
            let mut reader = Exchange {
                reply: io::Cursor::new(frame),
                request: Vec::new(),
            };
            assert!(exchange(&mut reader, "run-seat", "demo:ITEM", &head).is_err());
        }
    }
}
