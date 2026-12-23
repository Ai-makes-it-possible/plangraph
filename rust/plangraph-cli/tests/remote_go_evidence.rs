//! Drive the installed GO command through its inherited result channel.
#![cfg(unix)]

#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{net::UnixStream, process::CommandExt},
    },
    process::{Command, Output},
};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    Checked,
    MetadataOnly,
    PreviousAttempt,
    DifferentHead,
    DifferentFamily,
    NegativeVerdict,
    DifferentPart,
}

/// Emit a checked owner wire header with its declared body size.
fn frame(stream: &mut UnixStream, length: usize, bytes: &[u8]) {
    stream.write_all(&(length as u32).to_be_bytes()).unwrap();
    stream.write_all(bytes).unwrap();
}

/// Act as the invocation's broker, sending witnessed evidence from an owner with no local files.
fn respond(mut stream: UnixStream, reply: Reply) {
    for (run, family) in [("run-muse", "muse"), ("run-deepseek", "deepseek")] {
        let mut length = [0; 4];
        stream.read_exact(&mut length).unwrap();
        let mut bytes = vec![0; u32::from_be_bytes(length) as usize];
        stream.read_exact(&mut bytes).unwrap();
        let request: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            request,
            json!({"version":1,"kind":"review","run_id":run,
            "item_key":"demo:REVIEW","head":HEAD})
        );
        let different_head = "d".repeat(40);
        let head = if reply == Reply::DifferentHead {
            different_head.as_str()
        } else {
            HEAD
        };
        let family = if reply == Reply::DifferentFamily {
            "deepseek"
        } else {
            family
        };
        let (verdict, rendered) = if reply == Reply::NegativeVerdict {
            ("REQUEST_CHANGES", "REQUEST_CHANGES")
        } else {
            ("PASS", "ACCEPT")
        };
        let part = if reply == Reply::DifferentPart {
            json!({"manifest_digest":"e".repeat(64),"index":2})
        } else {
            Value::Null
        };
        let answer = format!("FILES READ: src/lib.rs\nHEAD: {head}\nVERDICT: {rendered}\n");
        let bytes = serde_json::to_vec(&json!({
            "version":1,"owner":"owner","run_id":run,"generation":10,"attempt":2,
            "repository":"demo","item_keys":["demo:REVIEW"],"head":head,
            "base":"b".repeat(40),"diff_digest":"c".repeat(64),
            "part":part,"verdict":verdict,"answer":answer,"answer_bytes":answer.len(),
            "answer_digest":format!("{:x}", Sha256::digest(answer.as_bytes())),
            "witness":{"family":family,"model":"fixture","kind":"cli_reported","finish_reason":"stop"}
        })).unwrap();
        let header = serde_json::to_vec(&json!({
            "version":1,"owner":"owner","run_id":run,"generation":10,
            "attempt":{"attempt_id":if reply == Reply::PreviousAttempt {1} else {2}},
            "status":"completed","complete":reply != Reply::MetadataOnly,
            "report_type":"review","byte_length":if reply == Reply::MetadataOnly {0} else {bytes.len()},
            "digest":format!("{:x}", Sha256::digest(&bytes))
        }))
        .unwrap();
        frame(&mut stream, header.len(), &header);
        if reply != Reply::MetadataOnly {
            stream.write_all(&bytes).unwrap();
        }
        if reply != Reply::Checked {
            return;
        }
    }
}

/// Drive the installed binary from a host view without a local result artifact.
fn run(input: &std::path::Path, response: Option<Reply>) -> Output {
    let python = test_python::command();
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command
        .args(["router", "go-row"])
        .arg(input)
        .current_dir(input.parent().unwrap())
        .env("PG_SPAWND_PYTHON", python.get_program())
        .envs(
            python
                .get_envs()
                .filter_map(|(key, value)| value.map(|value| (key, value))),
        )
        .env_remove("PLANGRAPH_RESULT_HANDLE");
    let Some(reply) = response else {
        return command.output().unwrap();
    };
    let (server, inherited) = UnixStream::pair().unwrap();
    let fd = inherited.as_raw_fd();
    command.env("PLANGRAPH_RESULT_HANDLE", "3");
    // SAFETY: child file actions use async-signal-safe libc calls and fd remains
    // open through spawn. Descriptor 3 is the private broker channel for this invocation.
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(fd, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = command.spawn().unwrap();
    drop(inherited);
    let fixture = std::thread::spawn(move || respond(server, reply));
    let output = child.wait_with_output().unwrap();
    assert!(
        fixture.join().is_ok(),
        "GO command ended before the broker exchange: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn go_row_reads_checked_remote_seat_without_a_local_file() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("go.json");
    std::fs::write(&input, json!({
        "decision":"D-101","project":"demo","pr":1,"head":HEAD,
        "parts":[{"name":"reviewed","head":HEAD,"ci":"green","writer_family":"openai","seats":[
            {"leg":"opencode-go-muse-ember","reviewer_family":"muse","review_file":"run:run-muse@demo:REVIEW"},
            {"leg":"opencode-go-deepseek-v4-flash","reviewer_family":"deepseek","review_file":"run:run-deepseek@demo:REVIEW"}]}]
    }).to_string()).unwrap();
    let output = run(&input, Some(Reply::Checked));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("GO #1 GO-HEAD"));
    for outcome in [
        None,
        Some(Reply::MetadataOnly),
        Some(Reply::PreviousAttempt),
        Some(Reply::DifferentHead),
        Some(Reply::DifferentFamily),
        Some(Reply::NegativeVerdict),
        Some(Reply::DifferentPart),
    ] {
        let output = run(&input, outcome);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        let expected = match outcome {
            None => "checked result grant unavailable",
            Some(Reply::DifferentFamily | Reply::NegativeVerdict | Reply::DifferentPart) => {
                "checked review does not match the GO seat"
            }
            _ => "checked result reply did not match requested evidence",
        };
        assert!(stderr.contains(expected), "{outcome:?}: {stderr}");
    }
}
