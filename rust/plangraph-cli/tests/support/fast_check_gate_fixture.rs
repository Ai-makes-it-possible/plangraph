use std::{fs, path::Path};

/// Install the same commit gate that a real checkout supplies to fast checks.
pub(super) fn install(root: &Path) {
    let tools = root.join("tools");
    fs::create_dir_all(&tools).unwrap();
    fs::write(
        tools.join("ci_commit_gate.py"),
        include_bytes!("../../../../tools/ci_commit_gate.py"),
    )
    .unwrap();
}
