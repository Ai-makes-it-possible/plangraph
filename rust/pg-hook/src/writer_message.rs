//! Preserve Git's editor tail while validating the effective writer message.
use super::{config_value, TRAILER_POLICY_ERROR};
use std::{
    io::Write,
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
pub(super) fn clean_message(raw: &[u8]) -> Result<CleanedMessage, Box<dyn std::error::Error>> {
    let cleanup = config_value("commit.cleanup")?;
    if cleanup.as_deref() == Some("verbatim") {
        return Ok(CleanedMessage {
            bytes: raw.to_vec(),
            cut: raw.len(),
            comment: None,
        });
    }
    // Git sets GIT_EDITOR=: when no editor is used (-m/-F/--no-edit).
    // Its default cleanup then preserves comments, unlike editor commits.
    let editor = std::env::var_os("GIT_EDITOR").as_deref() != Some(std::ffi::OsStr::new(":"));
    let strip_comments = match cleanup.as_deref() {
        Some("strip" | "scissors") => true,
        Some("whitespace" | "verbatim") => false,
        _ => editor,
    };
    // Git chooses the prefix for commentString/auto. The scissors suffix is
    // fixed; do not second-guess its choice by reading only commentChar.
    let scissors = b" ------------------------ >8 ------------------------";
    let marker = raw
        .split_inclusive(|b| *b == b'\n')
        .scan(0, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some((start, line))
        })
        .find(|(_, line)| line.strip_suffix(b"\n").unwrap_or(line).ends_with(scissors))
        .filter(|_| strip_comments);
    let cut = marker.map_or(raw.len(), |(offset, _)| offset);
    let mut command = Command::new("git");
    let marker_prefix = marker.map(|(_, line)| {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        &line[..line.len() - scissors.len()]
    });
    let configured = config_value("core.commentString")?.or(config_value("core.commentChar")?);
    // With auto and no verbose diff, Git's generated comment block includes
    // standalone prefix lines. The last such line identifies its chosen char.
    let auto_prefix = if strip_comments && configured.as_deref() == Some("auto") {
        raw.split(|b| *b == b'\n')
            .rev()
            .find(|line| line.len() == 1 && b"#;@!$%^&|:".contains(&line[0]))
    } else {
        None
    };
    if let Some(prefix) = marker_prefix.or(auto_prefix) {
        let prefix = std::str::from_utf8(prefix)?;
        if !prefix.is_empty() {
            command
                .arg("-c")
                .arg(format!("core.commentString={prefix}"));
            if prefix.len() == 1 {
                command.arg("-c").arg(format!("core.commentChar={prefix}"));
            }
        }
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
            input.write_all(&raw[..cut])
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
    let comment = if strip_comments {
        Some(
            marker_prefix
                .or(auto_prefix)
                .map(std::str::from_utf8)
                .transpose()?
                .or(configured.as_deref())
                .filter(|prefix| *prefix != "auto")
                .unwrap_or("#")
                .to_owned(),
        )
    } else {
        None
    };
    Ok(CleanedMessage {
        bytes: cleaned.stdout,
        cut,
        comment,
    })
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
    let mut remaining = effective;
    let mut rewritten = Vec::with_capacity(raw.len() + writer.len() + 3);
    let mut inserted = false;
    for line in body.split_inclusive('\n') {
        if keep(line) {
            let in_block = remaining <= block_len;
            remaining -= 1;
            if !in_block || !line.starts_with("Writer: ") {
                rewritten.extend_from_slice(line.as_bytes());
            }
            if remaining == 0 {
                append_writer(&mut rewritten, writer, block_len == 0 && effective > 0);
                inserted = true;
            }
        } else {
            rewritten.extend_from_slice(line.as_bytes());
        }
    }
    if !inserted {
        let mut prefix = Vec::new();
        append_writer(&mut prefix, writer, false);
        prefix.extend(rewritten);
        rewritten = prefix;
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
    gate.stdin
        .take()
        .ok_or("missing gate stdin")?
        .write_all(cleaned)?;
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
