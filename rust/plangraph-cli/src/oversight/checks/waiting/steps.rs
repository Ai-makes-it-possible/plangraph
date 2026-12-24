//! The commands an operator step asks for: their proof line and wrong-host guard.
use regex::Regex;
use std::sync::LazyLock;

/// Check the proof line and the wrong-host guard of the commands an item asks for.
pub(super) fn step_faults(text: &str) -> Vec<(&'static str, String)> {
    static TESTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^tested:[ \t]+\S+[ \t]+\S[^\n]*$").expect("valid proof pattern")
    });
    static HOST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^host:[ \t]+(\S+)[ \t]*$").expect("valid host pattern"));
    let (blocks, metadata) = step_parts(text);
    let mut faults = Vec::new();
    if !blocks.is_empty() && !TESTED.is_match(&metadata) {
        faults.push(("operator_step_untested", "lacks host probe evidence".into()));
    }
    if let Some(found) = HOST.captures(&metadata) {
        let host = &found[1];
        let guarded = blocks.first().is_some_and(|(shell, body)| {
            guard(host, shell).is_some_and(|(opening, closing)| {
                body.starts_with(&opening) && body.trim_end().ends_with(&format!("\n{closing}"))
            })
        });
        if !guarded {
            faults.push(("operator_step_no_guard", format!("lacks guard for {host}")));
        }
    }
    faults
}

/// The exact opening and closing lines that keep a step off the wrong host.
fn guard(host: &str, shell: &str) -> Option<(String, &'static str)> {
    let valid = !host.is_empty()
        && host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c));
    let message = format!("WRONG HOST: run this on {host}");
    match shell {
        "sh" if valid => Some((
            format!("if [ \"$(hostname -s)\" != \"{host}\" ]; then\n  echo \"{message}\"\nelse\n"),
            "fi",
        )),
        "pwsh" if valid => Some((
            format!(
                "if ($env:COMPUTERNAME -cne \"{host}\") {{\n  Write-Output \"{message}\"\n}} else {{\n"
            ),
            "}",
        )),
        _ => None,
    }
}

/// Split fenced commands and prompt lines from the metadata around them.
fn step_parts(text: &str) -> (Vec<(String, String)>, String) {
    let (mut blocks, mut outside) = (Vec::new(), Vec::new());
    let mut current: Option<(char, String, String)> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        let fence = trimmed
            .chars()
            .next()
            .filter(|c| matches!(c, '`' | '~'))
            .filter(|&c| trimmed.chars().take_while(|&next| next == c).count() >= 3);
        match (fence, current.take()) {
            (Some(mark), None) => {
                let shell = trimmed.trim_start_matches(mark).trim().to_owned();
                current = Some((mark, shell, String::new()));
            }
            (Some(mark), Some((open, shell, body))) if mark == open => blocks.push((shell, body)),
            (Some(_), open) => current = open,
            (None, Some((mark, shell, mut body))) => {
                body.push_str(line);
                body.push('\n');
                current = Some((mark, shell, body));
            }
            (None, None) => {
                outside.push(line);
                if let Some(command) = line.strip_prefix("$ ").or(line.strip_prefix("! ")) {
                    blocks.push((String::new(), format!("{command}\n")));
                }
            }
        }
    }
    if let Some((_, shell, body)) = current {
        blocks.push((shell, body));
    }
    (blocks, outside.join("\n"))
}
