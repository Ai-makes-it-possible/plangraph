//! Shared writer prompt headers and the bounded opening skill preface.

pub const ROLE_HEADERS: &str = include_str!("../../../src/plangraph/config/role_headers.json");
pub const PREFACE_LINES: usize = 12;

/// Read a leading skill frontmatter name, allowing a brief title before it.
pub fn leading_skill(prompt: &str) -> Option<&str> {
    let mut lines = prompt.trim_start().lines().take(PREFACE_LINES);
    while let Some(line) = lines.next() {
        if line.trim() == "---" {
            if let Some(name) = lines
                .next()
                .and_then(|line| line.trim().strip_prefix("name: "))
            {
                return Some(name);
            }
        }
    }
    None
}
