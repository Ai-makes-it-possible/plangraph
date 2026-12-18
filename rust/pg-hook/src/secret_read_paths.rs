//! Resolve file operands against the shared credential-path policy.
use pg_hook::shell_argv::{normalize_path, DirectoryBuiltin};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct SecretPaths {
    home_relative: Vec<String>,
    config_home_relative: Vec<String>,
    session_guard_extra_home_relative: Vec<String>,
    session_guard_public_config_relative: Vec<String>,
}

/// Resolve home and absolute config-home entries from the versioned path policy.
fn session_guard_paths(
    home: &Path,
    xdg_config_home: Option<&Path>,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let policy: SecretPaths = serde_json::from_str(include_str!(
        "../../../src/plangraph/config/secret_paths.json"
    ))
    .expect("valid credential path policy");
    let default = home.join(".config");
    let mut paths = policy
        .home_relative
        .iter()
        .chain(&policy.session_guard_extra_home_relative)
        .map(|path| home.join(path))
        .collect::<Vec<_>>();
    let mut public = Vec::new();
    for root in std::iter::once(default.as_path())
        .chain(xdg_config_home.filter(|path| path.is_absolute() && *path != default))
    {
        paths.extend(
            policy
                .config_home_relative
                .iter()
                .map(|path| root.join(path)),
        );
        let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        public.extend(
            policy
                .session_guard_public_config_relative
                .iter()
                .map(|path| canonical.join(path)),
        );
    }
    (paths, public)
}

const MAX_WALK: usize = 4096;

/// The host facts a path check needs.
#[derive(Clone)]
pub struct Context {
    home: PathBuf,
    xdg: PathBuf,
    cwd: PathBuf,
    previous_cwd: Option<PathBuf>,
    directory_stack: Vec<PathBuf>,
    pub(super) deny: Vec<PathBuf>,
    public: Vec<PathBuf>,
}

impl Context {
    pub(super) fn new(home: &Path, xdg_config_home: Option<&Path>, cwd: &Path) -> Self {
        let (mut deny, public) = session_guard_paths(home, xdg_config_home);
        // A symlinked home must not hide a denied path: add the resolved spelling too.
        let resolved: Vec<PathBuf> = deny
            .iter()
            .filter_map(|path| std::fs::canonicalize(path).ok())
            .collect();
        deny.extend(resolved);
        Context {
            home: home.to_path_buf(),
            xdg: xdg_config_home
                .map(Path::to_path_buf)
                .unwrap_or_else(|| home.join(".config")),
            cwd: cwd.to_path_buf(),
            previous_cwd: None,
            directory_stack: Vec::new(),
            deny,
            public,
        }
    }

    fn expand(&self, word: &str) -> String {
        let home = self.home.to_string_lossy();
        let xdg = self.xdg.to_string_lossy();
        let mut text = word.to_owned();
        if text == "~" || text.starts_with("~/") {
            text = format!("{home}{}", &text[1..]);
        }
        for (name, value) in [("HOME", &home), ("XDG_CONFIG_HOME", &xdg)] {
            text = text
                .replace(&format!("${{{name}}}"), value)
                .replace(&format!("${name}"), value);
        }
        text
    }

    /// Follow a literal cd or directory stack command in the current shell.
    pub(super) fn change_directory(&mut self, action: DirectoryBuiltin<'_>) {
        use DirectoryBuiltin::*;
        match action {
            Cd(word, physical) => {
                self.chdir(word, physical);
            }
            Push(word) => {
                let previous = self.cwd.clone();
                if self.chdir(word, false) {
                    self.directory_stack.push(previous);
                }
            }
            Pop | Swap => {
                if let Some(destination) = self.directory_stack.pop() {
                    let previous = std::mem::replace(&mut self.cwd, destination);
                    if matches!(action, Swap) {
                        self.directory_stack.push(previous.clone());
                    }
                    self.previous_cwd = Some(previous);
                }
            }
            StackOnly | Unknown => self.directory_stack.clear(),
        }
    }

    /// Retain the previous directory for a later `cd -`.
    fn chdir(&mut self, word: &str, physical: bool) -> bool {
        let path = if word == "-" {
            let Some(previous) = &self.previous_cwd else {
                return false;
            };
            previous.clone()
        } else {
            self.cwd.join(self.expand(word))
        };
        let destination = if physical {
            std::fs::canonicalize(&path).ok()
        } else {
            Some(normalize_path(&path))
        };
        if let Some(destination) = destination.filter(|dir| dir.is_dir()) {
            self.previous_cwd = Some(std::mem::replace(&mut self.cwd, destination));
            return true;
        }
        false
    }

    /// Resolve wrapper directories for the child while leaving the invoking shell in place.
    pub(super) fn in_directories(&self, directories: &[&str]) -> Self {
        let mut child = self.clone();
        for directory in directories {
            let path = child.cwd.join(child.expand(directory));
            child.cwd = path.canonicalize().unwrap_or(path);
        }
        child
    }

    /// Match a pathname as written or through a symlink to a protected location.
    fn denied(&self, path: &Path) -> bool {
        let resolved = std::fs::canonicalize(path).ok();
        if resolved
            .as_ref()
            .is_some_and(|real| self.public.contains(real))
        {
            return false;
        }
        let lexical = normalize_path(path);
        self.deny.iter().any(|denied| {
            lexical.starts_with(denied)
                || resolved
                    .as_ref()
                    .is_some_and(|real| real.starts_with(denied))
        })
    }

    /// A recursive search includes a credential directory even when its root is higher up.
    pub(super) fn secret_in_search(&self, word: &str) -> Option<PathBuf> {
        self.secret_in(word).or_else(|| {
            let root = self.cwd.join(self.expand(word));
            let root = std::fs::canonicalize(root).ok()?;
            self.deny.iter().find(|dir| dir.starts_with(&root)).cloned()
        })
    }

    /// The first existing or literal path a word names that lies under the credential list.
    pub(super) fn secret_in(&self, word: &str) -> Option<PathBuf> {
        let word = word
            .split_once('=')
            .filter(|_| word.starts_with('-'))
            .map_or(word, |(_, v)| v);
        if word.is_empty() || word.starts_with('-') {
            return None;
        }
        let mut pending = vec![word.to_owned()];
        for _ in 0..MAX_WALK {
            let pattern = pending.pop()?;
            if let Some((before, alternatives, after)) = brace_alternatives(&pattern) {
                if pending.len() + alternatives.len() > MAX_WALK {
                    return Some(self.cwd.join(&pattern));
                }
                pending.extend(
                    alternatives
                        .into_iter()
                        .map(|part| format!("{before}{part}{after}")),
                );
            } else if let Some(path) = self.secret_pattern(&self.expand(&pattern)) {
                return Some(path);
            }
        }
        // Excessive expansion cannot be checked within the guard's budget.
        pending.last().map(|pattern| self.cwd.join(pattern))
    }

    /// Check a single pathname or glob after expanding shell alternatives.
    fn secret_pattern(&self, pattern: &str) -> Option<PathBuf> {
        let path = self.cwd.join(pattern);
        if has_glob(pattern) {
            let hits = expand_glob(&path);
            if let Some(hit) = hits.iter().find(|hit| self.denied(hit)) {
                return Some(hit.clone());
            }
            // An empty expansion under a denied directory still names that directory.
            let literal: PathBuf = path
                .components()
                .take_while(|c| !has_glob(&c.as_os_str().to_string_lossy()))
                .collect();
            return self.denied(&literal).then_some(literal);
        }
        self.denied(&path).then_some(path)
    }
}

/// Split the first expandable brace group, preserving its surrounding and nested content.
fn brace_alternatives(pattern: &str) -> Option<(&str, Vec<String>, &str)> {
    let mut groups = Vec::new();
    for (at, ch) in pattern.char_indices() {
        match ch {
            '{' => groups.push((at, Vec::new())),
            ',' => {
                if let Some((_, separators)) = groups.last_mut() {
                    separators.push(at);
                }
            }
            '}' => {
                let Some((start, mut separators)) = groups.pop() else {
                    continue;
                };
                let parts = if separators.is_empty() {
                    let Some(range) = brace_range(&pattern[start + 1..at]) else {
                        continue;
                    };
                    range
                } else {
                    separators.push(at);
                    let mut part_start = start + 1;
                    separators
                        .into_iter()
                        .map(|end| {
                            let part = pattern[part_start..end].to_owned();
                            part_start = end + 1;
                            part
                        })
                        .collect()
                };
                return Some((&pattern[..start], parts, &pattern[at + 1..]));
            }
            _ => {}
        }
    }
    None
}

/// Expand a shell's integer or ASCII-letter range with optional stride and numeric padding.
fn brace_range(group: &str) -> Option<Vec<String>> {
    let mut parts = group.split("..");
    let first = parts.next()?;
    let last = parts.next()?;
    let step = match parts.next() {
        Some(step) => i128::from(step.parse::<i64>().ok()?).abs().max(1),
        None => 1,
    };
    if parts.next().is_some() {
        return None;
    }
    let letter = |end: &str| {
        (end.len() == 1 && end.as_bytes()[0].is_ascii_alphabetic())
            .then(|| i128::from(end.as_bytes()[0]))
    };
    let letters = letter(first).zip(letter(last));
    let (start, end) = match letters {
        Some(bounds) => bounds,
        None => (
            first.parse::<i64>().ok()?.into(),
            last.parse::<i64>().ok()?.into(),
        ),
    };
    let padded = [first, last].into_iter().any(|end| {
        let digits = end.trim_start_matches(['-', '+']);
        digits.len() > 1 && digits.starts_with('0')
    });
    let width = if padded {
        first.len().max(last.len())
    } else {
        0
    };
    let count = (((end - start).abs() / step) + 1).min((MAX_WALK + 1) as i128);
    let step = if start <= end { step } else { -step };
    Some(
        (0..count)
            .map(|offset| {
                let value = start + offset * step;
                if letters.is_some() {
                    char::from(value as u8).to_string()
                } else {
                    format!("{value:0width$}")
                }
            })
            .collect(),
    )
}

fn has_glob(text: &str) -> bool {
    text.contains(['*', '?', '['])
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn chdir_uses_the_last_directory_mode_in_option_clusters() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let physical = root.join("physical");
        std::fs::create_dir_all(physical.join("child")).unwrap();
        std::os::unix::fs::symlink(physical.join("child"), root.join("alias")).unwrap();
        for (options, expected) in [
            (&["-LP"][..], &physical),
            (&["-PL"][..], &root),
            (&["-PL", "-P"][..], &physical),
        ] {
            let mut context = Context::new(&root, None, &root);
            let args = options
                .iter()
                .copied()
                .chain(["alias/.."])
                .map(str::to_owned)
                .collect::<Vec<_>>();
            context.change_directory(pg_hook::shell_argv::directory_builtin("cd", &args).unwrap());
            assert_eq!(&context.cwd, expected, "{options:?}");
        }
    }
}

/// Expand a glob against the file system, one component at a time, within a visit budget.
fn expand_glob(pattern: &Path) -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::new()];
    let mut budget = MAX_WALK;
    for component in pattern.components() {
        let name = component.as_os_str().to_string_lossy().into_owned();
        let mut next = Vec::new();
        for base in &paths {
            if !has_glob(&name) {
                next.push(base.join(&name));
                continue;
            }
            let Ok(matcher) = globset::Glob::new(&name).map(|glob| glob.compile_matcher()) else {
                continue;
            };
            let Ok(entries) = std::fs::read_dir(base) else {
                continue;
            };
            for entry in entries.flatten() {
                budget = budget.saturating_sub(1);
                if budget == 0 {
                    return next;
                }
                let entry_name = entry.file_name();
                if matcher.is_match(Path::new(&entry_name)) {
                    next.push(base.join(entry_name));
                }
            }
        }
        paths = next;
    }
    paths.retain(|path| path.exists());
    paths
}
