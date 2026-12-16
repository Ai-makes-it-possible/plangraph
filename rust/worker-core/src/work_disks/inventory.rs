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

/// List Git work copies outside every configured drive root without following reparse points.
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
            if entry.file_name() == ".git" || !entry.file_type()?.is_dir() {
                continue;
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                if entry.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    continue;
                }
            }
            pending.push(entry.path());
        }
    }
    Ok(outside.into_iter().collect())
}

#[cfg(all(test, windows))]
mod tests {
    /// Inventory does not enter a directory junction whose target is outside the scan root.
    #[test]
    fn beta_regression_inventory_does_not_follow_a_junction() {
        let layout = tempfile::tempdir().unwrap();
        let scan = layout.path().join("scan");
        let managed = layout.path().join("managed");
        std::fs::create_dir(&scan).unwrap();
        std::fs::create_dir(&managed).unwrap();
        let (outside, _) = crate::testutil::repo();
        let link = scan.join("junction");
        let output = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(outside.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let inventory = super::outside_work_root(&managed, &[scan]);
        std::fs::remove_dir(&link).unwrap();
        assert!(inventory.unwrap().is_empty());
    }
}

/// An alias for the managed root is allowed while a project-level symlink is refused.
#[cfg(all(test, unix))]
#[test]
fn alpha_regression_prepares_checkout_under_a_symlinked_host_root() {
    use crate::work_disks::{prepare_project_root, CheckoutKind};
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("root");
    let alias = fixture.path().join("alias");
    std::fs::create_dir(&root).unwrap();
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    let created = prepare_project_root(&alias, "demo", CheckoutKind::Runs).unwrap();
    assert_eq!(created, root.join("demo/runs"));
    std::os::unix::fs::symlink(&root, root.join("escape")).unwrap();
    assert!(prepare_project_root(&alias, "escape", CheckoutKind::Runs).is_err());
}
