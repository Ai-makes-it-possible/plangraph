//! A throwaway host: a home directory and, when asked, a separate XDG state directory.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

pub struct Host {
    root: tempfile::TempDir,
    pub xdg: Option<&'static str>,
}
impl Host {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("home")).unwrap();
        Self { root, xdg: None }
    }
    pub fn root(&self) -> &Path {
        self.root.path()
    }
    pub fn home(&self) -> PathBuf {
        self.root().join("home")
    }
    pub fn state(&self, rest: &str) -> PathBuf {
        match self.xdg {
            Some(name) if !name.is_empty() => self.root().join(name).join(rest),
            _ => self.home().join(".local/state").join(rest),
        }
    }
    pub fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command.env_clear().env("HOME", self.home());
        if let Some(name) = self.xdg {
            let value = if name.is_empty() {
                PathBuf::new()
            } else {
                self.root().join(name)
            };
            command.env("XDG_STATE_HOME", value);
        }
        command
            .current_dir(self.root())
            .arg("namespace")
            .args(args)
            .output()
            .unwrap()
    }
}
pub fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}
pub fn rows(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}
pub fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}
/// Every entry below `dir` with its content or link target, links not followed.
pub fn snapshot(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let kind = fs::symlink_metadata(&path).unwrap().file_type();
        if kind.is_symlink() {
            found.push(format!("{} -> {:?}", path.display(), fs::read_link(&path)));
        } else if kind.is_dir() {
            found.push(format!("{}/", path.display()));
            found.extend(snapshot(&path));
        } else {
            found.push(format!("{} = {:?}", path.display(), fs::read(&path)));
        }
    }
    found.sort();
    found
}
