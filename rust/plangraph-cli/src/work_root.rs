//! Resolve the selected host's checkout directory and inspect legacy locations.
use pg_worker_core::work_disks::{self, CheckoutKind};
use std::path::PathBuf;

const USAGE: &str = "usage: plangraph work-root --project ID --kind runs|clones|trains|review | plangraph work-root --outside DIRECTORY...";

/// Print a managed checkout directory or list work copies outside it in the supplied inventory.
pub(crate) fn run(args: &[String]) -> i32 {
    match execute(args) {
        Ok(outside) => i32::from(outside),
        Err(error) => {
            eprintln!("plangraph work-root: {error}");
            2
        }
    }
}

fn execute(args: &[String]) -> Result<bool, String> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let selected = || work_disks::required_work_root().map_err(|error| error.to_string());
    match args.as_slice() {
        ["--project", project, "--kind", kind] => {
            let kind = CheckoutKind::parse(kind).ok_or(USAGE)?;
            let root = work_disks::prepare_project_root(&selected()?, project, kind)
                .map_err(|error| error.to_string())?;
            println!(
                "{}",
                pg_worker_core::workspace_launch::git_worktree_path(&root).display()
            );
            Ok(false)
        }
        ["--outside", dirs @ ..] if !dirs.is_empty() => {
            let dirs: Vec<_> = dirs.iter().map(PathBuf::from).collect();
            let outside = work_disks::outside_work_root(&selected()?, &dirs)
                .map_err(|error| error.to_string())?;
            for path in &outside {
                println!("{}", path.display());
            }
            Ok(!outside.is_empty())
        }
        _ => Err(USAGE.into()),
    }
}
