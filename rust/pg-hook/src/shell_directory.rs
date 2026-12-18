//! Track literal shell directory changes and validate the destinations they use.
use crate::shell_argv::DirectoryBuiltin;
use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};

/// Known working and previous directories, with the remaining stack in shell order.
#[derive(Clone)]
pub struct ShellDirectories {
    cwd: Option<PathBuf>,
    previous: Option<PathBuf>,
    stack: Option<VecDeque<PathBuf>>,
}

impl ShellDirectories {
    /// Start tracking a shell with an initially empty directory stack.
    pub fn new(cwd: Option<PathBuf>) -> Self {
        Self {
            cwd,
            previous: None,
            stack: Some(VecDeque::new()),
        }
    }

    /// Return the current directory when the preceding commands established it.
    pub fn cwd(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    /// Join a path to a known working directory, or use an absolute path directly.
    pub fn resolve(&self, path: &Path) -> Option<PathBuf> {
        if path.is_absolute() {
            Some(path.to_owned())
        } else {
            Some(self.cwd()?.join(path))
        }
    }

    /// Forget the location and stack when a state-changing command cannot be resolved.
    pub fn invalidate(&mut self) {
        self.cwd = None;
        self.previous = None;
        self.stack = None;
    }

    /// Follow one builtin using the caller's expansion rules. A failed literal change keeps cwd.
    pub fn apply(
        &mut self,
        action: DirectoryBuiltin<'_>,
        expand: impl FnOnce(&str) -> Option<PathBuf>,
    ) -> bool {
        use DirectoryBuiltin::*;
        match action {
            Cd(word, _) | Push(word) | StackPush(word) => {
                let path = expand(word);
                if matches!(action, StackPush(_)) {
                    if let Some((stack, path)) = self.stack.as_mut().zip(path) {
                        stack.push_front(path);
                    } else {
                        self.stack = None;
                    }
                    return true;
                }
                let Some(path) = path else {
                    self.invalidate();
                    return false;
                };
                if !self.enter(&path, matches!(action, Cd(_, true))) {
                    return false;
                }
                if matches!(action, Push(_)) {
                    if let Some((stack, previous)) = self.stack.as_mut().zip(self.previous.clone())
                    {
                        stack.push_front(previous);
                    } else {
                        self.stack = None;
                    }
                }
                true
            }
            Pop | Swap | Rotate { .. } | Remove { .. } => self.enter_stack(action),
            StackOnly => {
                self.stack = None;
                true
            }
            Unknown => {
                self.invalidate();
                false
            }
        }
    }

    /// Follow a stack entry only after verifying that the shell can still enter it.
    fn enter_stack(&mut self, action: DirectoryBuiltin<'_>) -> bool {
        use DirectoryBuiltin::*;
        let Some(stack) = &mut self.stack else {
            self.invalidate();
            return false;
        };
        let offset = match action {
            Rotate {
                index,
                from_end: true,
            }
            | Remove {
                index,
                from_end: true,
            } => stack.len().checked_sub(index),
            Rotate {
                index,
                from_end: false,
            }
            | Remove {
                index,
                from_end: false,
            } => Some(index),
            _ => Some(1),
        };
        let Some(offset) = offset else { return false };
        let remove = matches!(action, Pop | Remove { .. });
        if remove && offset > 0 && matches!(action, Remove { .. }) {
            return stack.remove(offset - 1).is_some();
        }
        if offset == 0 && !remove {
            return self.enter(Path::new("."), false);
        }
        let offset = offset.max(1);
        let Some(path) = stack.get(offset - 1).cloned() else {
            return false;
        };
        if !self.enter(&path, false) {
            if !remove {
                self.stack = None;
            }
            return false;
        }
        let stack = self.stack.as_mut().expect("tracked stack");
        if remove {
            stack.pop_front();
        } else if let Some(previous) = self.previous.clone() {
            if matches!(action, Swap) {
                stack[0] = previous;
            } else {
                stack.push_front(previous);
                stack.rotate_left(offset);
                stack.pop_front();
            }
        } else {
            self.stack = None;
        }
        true
    }

    /// Update working and previous directories after a successful change, including `cd -`.
    fn enter(&mut self, path: &Path, physical: bool) -> bool {
        let path = if path.as_os_str() == "-" {
            let Some(previous) = self.previous.clone() else {
                self.invalidate();
                return false;
            };
            previous
        } else {
            let Some(path) = self.resolve(path) else {
                return false;
            };
            path
        };
        let Some(destination) = destination(&path, physical) else {
            return false;
        };
        self.previous = self.cwd.replace(destination);
        true
    }
}

/// Logical cd must traverse each directory it folds away with a parent component.
fn destination(path: &Path, physical: bool) -> Option<PathBuf> {
    if physical {
        let real = path.canonicalize().ok()?;
        return real.is_dir().then_some(real);
    }
    let mut logical = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                if !logical.is_dir() {
                    return None;
                }
                logical.pop();
            }
            Component::CurDir => {}
            component => logical.push(component.as_os_str()),
        }
    }
    logical.is_dir().then_some(logical)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rotation to the current entry must still verify that the directory exists.
    #[test]
    fn review_current_rotation_checks_deleted_directory() {
        let temp = tempfile::tempdir().unwrap();
        let gone = temp.path().join("gone");
        std::fs::create_dir(&gone).unwrap();
        let mut directory = ShellDirectories::new(Some(gone.clone()));
        std::fs::remove_dir(gone).unwrap();
        for from_end in [false, true] {
            let rotate = DirectoryBuiltin::Rotate { index: 0, from_end };
            assert!(!directory.apply(rotate, |_| unreachable!()));
        }
    }
}
