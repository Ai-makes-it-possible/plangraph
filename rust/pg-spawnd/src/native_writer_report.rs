use super::{resume, Driver};
use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;
use std::{io::Read, path::Path};

static PROMPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[\s=;|&(]|\\)read-host(?:[\s;|&)]|$)")
        .expect("valid PowerShell command pattern")
});
static SHELL_READ: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[;|&(]\s*|\b(?:if|then|elif|else|do|while|until)\s+)read(?:[\s;|&)]|$)")
        .expect("valid shell command pattern")
});
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"<[\p{L}_][\p{L}\p{N}_ ./:-]*>").expect("valid placeholder pattern")
});

/// Check shell fences in a writer report before treating it as a batch handoff.
pub(super) fn lint(text: &str) -> Result<(), String> {
    let mut fence: Option<(u8, usize, bool)> = None;
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim_start_matches(' ');
        let marker = line.as_bytes().first().copied().unwrap_or_default();
        let width = line.bytes().take_while(|&byte| byte == marker).count();
        let marker_line = matches!(marker, b'`' | b'~') && raw.len() - line.len() < 4;
        if let Some((open, minimum, commands)) = fence {
            if marker_line && marker == open && width >= minimum && line[width..].trim().is_empty()
            {
                fence = None;
            } else if let Some(reason) = commands.then(|| command_problem(line.trim())).flatten() {
                return Err(format!("writer status line {}: {reason}", index + 1));
            }
        } else if marker_line && width >= 3 {
            let language = line[width..].split_whitespace().next().unwrap_or("");
            let commands = matches!(
                language.to_ascii_lowercase().as_str(),
                "" | "bash"
                    | "sh"
                    | "zsh"
                    | "fish"
                    | "shell"
                    | "shell-session"
                    | "console"
                    | "powershell"
                    | "ps1"
                    | "pwsh"
                    | "cmd"
                    | "bat"
            );
            fence = Some((marker, width, commands));
        }
    }
    Ok(())
}

/// Name the first interactive input or placeholder found on one command line.
fn command_problem(line: &str) -> Option<&'static str> {
    let line = line.strip_prefix("$ ").unwrap_or(line);
    if line.starts_with('#') {
        None
    } else if PROMPT.is_match(line) {
        Some("interactive Read-Host command requires unattended arguments")
    } else if SHELL_READ.is_match(line) {
        Some("interactive read command requires unattended arguments")
    } else if PLACEHOLDER.is_match(line) {
        Some("command contains an angle-bracket placeholder")
    } else {
        None
    }
}

/// Collect outstanding items or report why the writer cannot finish them.
fn unreported_items(record: &Value) -> Result<Vec<String>, (i32, String)> {
    let brief = record["manifest"]["brief"].as_str().unwrap_or_default();
    if crate::role_header::skill_name(brief) != "batch-writer" {
        return Ok(Vec::new());
    }
    let mut declared = pg_spawnd::lane_guard::record_keys(record);
    let mut status = String::new();
    if let Some(path) = record["writer_status_path"].as_str() {
        use pg_spawnd::record_file::{open_record, MAX_RECORD_BYTES};
        match open_record(Path::new(path)) {
            Ok(file) => {
                file.take(MAX_RECORD_BYTES + 1)
                    .read_to_string(&mut status)
                    .map_err(|error| (7, format!("writer status: {error}")))?;
                if status.len() as u64 > MAX_RECORD_BYTES {
                    return Err((7, "writer status exceeds the file size limit".into()));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err((7, format!("writer status: {error}"))),
        }
    }
    lint(&status).map_err(|reason| (7, reason))?;
    for row in status.lines() {
        let Some((key, detail)) = ["DONE ", "SKIPPED ", "ALREADY DONE "]
            .into_iter()
            .find_map(|prefix| row.strip_prefix(prefix))
            .and_then(|row| row.split_once(' '))
        else {
            continue;
        };
        if !detail.trim().is_empty() {
            declared.remove(key);
        }
    }
    let outstanding: Vec<_> = declared.into_iter().collect();
    if !outstanding.is_empty() {
        let blocked = status
            .lines()
            .filter_map(|row| row.strip_prefix("BLOCKED ").map(str::trim))
            .find(|reason| !reason.is_empty());
        if let Some(reason) = blocked {
            return Err((
                7,
                format!(
                    "batch blocked with {} outstanding: {reason}",
                    outstanding.join(", ")
                ),
            ));
        }
    }
    Ok(outstanding)
}

/// Continue a batch after a commit or the first time an admitted key needs a status line.
pub(super) fn continue_batch(
    driver: &mut impl Driver,
    record: &mut Value,
    session: &str,
    committed: bool,
) -> Result<bool, (i32, String)> {
    let open = unreported_items(record)?;
    if open.is_empty() {
        return Ok(false);
    }
    let next = open.join(", ");
    let admitted = crate::native_writer_scope::admitted_keys(record);
    let previous = record["unreported_items"].as_array();
    let new_admission = open.iter().any(|key| {
        admitted.contains(key)
            && !previous.is_some_and(|keys| keys.iter().any(|entry| entry == key.as_str()))
    });
    record["unreported_items"] = json!(open);
    let used = record["batch_continuations"].as_u64().unwrap_or(0);
    if !(committed || new_admission) || used >= 6 || session.is_empty() {
        return Err((
            7,
            format!("batch incomplete: missing writer status for {next}"),
        ));
    }
    record["batch_continuations"] = json!(used + 1);
    resume(driver, record, session, &format!(
        "Continue with {next}. Write and check those items, record DONE or SKIPPED for each item and end your turn."
    ))?;
    Ok(true)
}
