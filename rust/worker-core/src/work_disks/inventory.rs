//! Inventory checkout paths relative to a managed host root.
use std::{
    io,
    path::{Path, PathBuf},
};

/// Inventory clones and linked worktrees reachable from explicit scan directories.
/// The scan follows neither directory symlinks nor Git administrative directories.
pub fn outside_work_root(root: &Path, scan: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    outside_work_roots(&[root.to_path_buf()], scan)
}

/// List Git work copies outside every configured drive root.
pub fn outside_work_roots(roots: &[PathBuf], scan: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    use std::{collections::BTreeSet, fs};
    let roots = roots
        .iter()
        .map(|root| root.canonicalize())
        .collect::<io::Result<Vec<_>>>()?;
    let mut pending: Vec<_> = scan
        .iter()
        .map(|path| path.canonicalize())
        .collect::<io::Result<_>>()?;
    let mut visited = BTreeSet::new();
    let mut outside = BTreeSet::new();
    while let Some(path) = pending.pop() {
        if !visited.insert(path.clone()) {
            continue;
        }
        if path
            .join(".git")
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_file() || meta.is_dir())
        {
            for worktree in crate::merged_sweep::inventory(&path)? {
                match Path::new(&worktree.path).canonicalize() {
                    Ok(tree) if !roots.iter().any(|root| tree.starts_with(root)) => {
                        outside.insert(tree);
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
        }
        for entry in fs::read_dir(&path)? {
            let entry = entry?;
            if entry.file_name() != ".git" && entry.file_type()?.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    Ok(outside.into_iter().collect())
}
