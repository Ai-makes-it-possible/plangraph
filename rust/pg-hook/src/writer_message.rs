//! Preserve Git's editor tail while validating the effective writer message.
use super::{config_value, writer_verbose, TRAILER_POLICY_ERROR};
use std::{
    path::Path,
    process::{Command, Stdio},
};

/// Git's effective message and the raw editor boundary used for mutation.
pub(super) struct CleanedMessage {
    pub(super) bytes: Vec<u8>,
    pub(super) cut: usize,
    pub(super) comment: Option<String>,
}

/// Run Git's effective message cleanup while retaining the raw editor boundary.
pub(super) fn clean_message(
    raw: &[u8],
    managed: bool,
) -> Result<CleanedMessage, Box<dyn std::error::Error>> {
    let cleanup = config_value("commit.cleanup")?;
    let verbatim = cleanup.as_deref() == Some("verbatim");
    // Git sets GIT_EDITOR=: when no editor is used (-m/-F/--no-edit).
    // Its default cleanup then preserves comments, unlike editor commits.
    let editor = std::env::var_os("GIT_EDITOR").as_deref() != Some(std::ffi::OsStr::new(":"));
    let scissors_mode = cleanup.as_deref() == Some("scissors");
    let strip_comments = match cleanup.as_deref() {
        Some("strip") => true,
        Some("whitespace" | "scissors" | "verbatim") => false,
        _ => editor,
    };
    let configured = configured_comment_prefix()?;
    let prefix = if configured.as_deref() == Some("auto") {
        // Git includes standalone comment-prefix lines in the editor status block.
        raw.split(|b| *b == b'\n')
            .rev()
            .find(|line| line.len() == 1 && b"#;@!$%^&|:".contains(&line[0]))
            .map(std::str::from_utf8)
            .transpose()?
            .unwrap_or("#")
    } else {
        configured
            .as_deref()
            .filter(|value| !value.is_empty())
            .unwrap_or("#")
    };
    let marker = format!("{prefix} ------------------------ >8 ------------------------");
    let marker = raw
        .split_inclusive(|byte| *byte == b'\n')
        .scan(0, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some((start, *offset, line.strip_suffix(b"\n").unwrap_or(line)))
        })
        .find(|(_, _, line)| *line == marker.as_bytes());
    let clean = |message: &[u8]| {
        if verbatim {
            Ok(message.to_vec())
        } else {
            stripspace(message, prefix, strip_comments)
        }
    };
    let (bytes, cut) = match marker {
        Some((cut, _, _))
            if editor && (scissors_mode || managed && writer_verbose::git_commit_is_verbose()) =>
        {
            (clean(&raw[..cut])?, cut)
        }
        Some((cut, _, _)) if managed => {
            // Git gives commit-msg the same file for -m and -v -m. Require both
            // possible cleanups to agree before authoring one trailing Writer.
            let truncated = clean(&raw[..cut])?;
            if truncated != clean(raw)? {
                return Err("ambiguous scissors line in managed message; remove it or use an editor with commit.cleanup=scissors".into());
            }
            (truncated, cut)
        }
        Some((cut, end, _)) if editor && !verbatim && verbose_tail(&raw[end..], prefix) => {
            (clean(&raw[..cut])?, cut)
        }
        _ => (clean(raw)?, raw.len()),
    };
    Ok(CleanedMessage {
        bytes,
        cut,
        comment: strip_comments.then(|| prefix.to_owned()),
    })
}

/// Use Git's whitespace and comment cleanup for the selected message bytes.
fn stripspace(
    message: &[u8],
    prefix: &str,
    strip_comments: bool,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut command = Command::new("git");
    command
        .arg("-c")
        .arg(format!("core.commentString={prefix}"));
    if prefix.len() == 1 {
        command.arg("-c").arg(format!("core.commentChar={prefix}"));
    }
    command.arg("stripspace");
    if strip_comments {
        command.arg("--strip-comments");
    }
    let mut cleaner = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let input = cleaner.stdin.take().ok_or("missing cleaner stdin")?;
    let cleaned = std::thread::scope(|scope| -> Result<_, std::io::Error> {
        let writer = scope.spawn(move || {
            let mut input = input;
            pg_worker_core::host_command::feed_stdin(&mut input, message)
        });
        let output = cleaner.wait_with_output();
        writer
            .join()
            .map_err(|_| std::io::Error::other("message writer panicked"))??;
        output
    })?;
    if !cleaned.status.success() {
        return Err("cannot clean commit message".into());
    }
    Ok(cleaned.stdout)
}

/// Read Git's two aliases together so the last applicable configuration wins.
fn configured_comment_prefix() -> Result<Option<String>, Box<dyn std::error::Error>> {
    let output = Command::new("git")
        .args([
            "config",
            "--null",
            "--get-regexp",
            r"^core\.comment(char|string)$",
        ])
        .output()?;
    match output.status.code() {
        Some(0) => Ok(std::str::from_utf8(&output.stdout)?
            .split_terminator('\0')
            .filter_map(|record| record.split_once('\n'))
            .next_back()
            .map(|(_, prefix)| prefix.to_owned())),
        Some(1) => Ok(None),
        _ => Err("cannot read Git comment prefix".into()),
    }
}

/// Recognize the two status comments and diff beneath Git's verbose boundary.
fn verbose_tail(tail: &[u8], prefix: &str) -> bool {
    let comment = format!("{prefix} ");
    let mut lines = tail.split(|byte| *byte == b'\n');
    let Some((first, second)) = lines.next().zip(lines.next()) else {
        return false;
    };
    first.starts_with(comment.as_bytes())
        && second.starts_with(comment.as_bytes())
        && lines.any(|line| line.starts_with(b"diff --git "))
}

/// Replace attribution inside the validated trailer block, preserving the raw editor tail.
pub(super) fn add_writer(
    raw: &[u8],
    cut: usize,
    comment: Option<&str>,
    block_len: usize,
    writer: &str,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let body = std::str::from_utf8(&raw[..cut])?;
    let keep = |line: &str| {
        !line.trim().is_empty() && !comment.is_some_and(|prefix| line.starts_with(prefix))
    };
    let effective = body.split_inclusive('\n').filter(|line| keep(line)).count();
    let subject_and_body = body
        .split_inclusive('\n')
        .filter(|line| keep(line) && !line.starts_with("Writer: "))
        .count();
    if subject_and_body == 0 {
        return Err("managed writer commit requires a subject".into());
    }
    let separate = block_len == 0 || (block_len == effective && subject_and_body == 1);
    let mut remaining = effective;
    let mut rewritten = Vec::with_capacity(raw.len() + writer.len() + 3);
    for line in body.split_inclusive('\n') {
        if keep(line) {
            let in_block = remaining <= block_len;
            remaining -= 1;
            if !in_block || !line.starts_with("Writer: ") {
                rewritten.extend_from_slice(line.as_bytes());
            }
            if remaining == 0 {
                append_writer(&mut rewritten, writer, separate);
            }
        } else {
            rewritten.extend_from_slice(line.as_bytes());
        }
    }
    rewritten.extend_from_slice(&raw[cut..]);
    Ok(rewritten)
}

/// Terminate the message line and separate a new trailer paragraph when necessary.
fn append_writer(bytes: &mut Vec<u8>, writer: &str, separate: bool) {
    if !bytes.is_empty() && !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    if separate {
        bytes.push(b'\n');
    }
    bytes.extend_from_slice(writer.as_bytes());
    bytes.push(b'\n');
}

/// Delegate trailer syntax to the installed validator and retain placement diagnostics.
pub(super) fn validate_message(
    gate_script: &Path,
    cleaned: &[u8],
) -> Result<(Vec<String>, Vec<String>), Box<dyn std::error::Error>> {
    let mut gate = Command::new("python3")
        // This bridge exposes the installed reader without maintaining another
        // paragraph parser. All placement checks and diagnostics stay in Rust.
        .arg("-c")
        .arg(concat!(
            "import json, runpy, sys; ",
            "gate = runpy.run_path(sys.argv[1]); message = sys.stdin.read(); ",
            "print(json.dumps([gate['_trailer_block_lines'](message), ",
            "gate['message_violations'](message)]))"
        ))
        .arg(gate_script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdin = gate.stdin.take().ok_or("missing gate stdin")?;
    pg_worker_core::host_command::feed_stdin(&mut stdin, cleaned)?;
    drop(stdin);
    let output = gate.wait_with_output()?;
    if !output.status.success() {
        return Err(TRAILER_POLICY_ERROR.into());
    }
    let (block, mut violations): (Vec<String>, Vec<String>) =
        serde_json::from_slice(&output.stdout)?;
    let message = std::str::from_utf8(cleaned)?;
    let mut remaining = message
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count();
    for (index, line) in message.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        if remaining > block.len() {
            if let Some((key, _)) = line.trim_start().split_once(':') {
                if ["Plan-Item", "Writer", "Hand-Edit", "Changelog", "Gate-Edit"]
                    .iter()
                    .any(|known| key.trim_end().eq_ignore_ascii_case(known))
                {
                    violations.push(format!(
                        "line {}: {} outside trailing trailer block",
                        index + 1,
                        key.trim_end()
                    ));
                }
            }
        }
        remaining -= 1;
    }
    Ok((block, violations))
}
