//! Branch lanes: an unmerged remote branch that carries a key's slug holds that key.
//!
//! The refs are those of the launch repository as of its last fetch; nothing is fetched. A
//! repository whose refs cannot be listed has no branch lanes: run records stay the authority.

use crate::lane_guard::{Lane, LaneSource};
use crate::lane_keeper::LaneKeys;
use pg_worker_core::feeder::lane;
use pg_worker_core::host_command;
use std::{
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

/// The longest a Git command may take when reading branch lanes.
pub(crate) const GIT_LIMIT: Duration = Duration::from_secs(10);

/// The lanes of one writer launch: those of `runs`, and the unmerged remote branches of `repo`
/// other than the launch's own.
pub(crate) struct WithBranches<'a> {
    pub runs: &'a dyn LaneSource,
    pub repo: Option<&'a Path>,
    /// The full ref the launch pushes to, which never holds its own launch.
    pub push_ref: Option<&'a str>,
    pub deadline: Option<Instant>,
}

impl LaneSource for WithBranches<'_> {
    fn lanes(&self, keys: &[String]) -> Vec<Lane> {
        let mut lanes = self.runs.lanes(keys);
        if let Some(repo) = self.repo {
            lanes.extend(branch_lanes(repo, self.push_ref, keys, self.deadline));
        }
        lanes
    }
}

/// The lowercase words of a key id or branch name.
fn tokens(value: &str) -> Vec<String> {
    value
        .to_lowercase()
        .split(['/', '-', '_', '.', ':'])
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether the words of the key's id stand in the branch as one unbroken run.
fn holds(branch: &[String], key: &str) -> bool {
    let slug = tokens(key.split_once(':').map_or(key, |(_, id)| id));
    !slug.is_empty() && branch.windows(slug.len()).any(|run| run == slug)
}

/// One lane for each remote branch, not merged into `origin/main`, that holds some of `keys`.
/// The branch checked out in `repo` and the branch of `push_ref` are the launch's own.
fn branch_lanes(
    repo: &Path,
    push_ref: Option<&str>,
    keys: &[String],
    deadline: Option<Instant>,
) -> Vec<Lane> {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo).args([
        "for-each-ref",
        "--no-merged=origin/main",
        "--format=%(refname)",
        "refs/remotes",
    ]);
    let listed = host_command::capture_before(&mut command, GIT_LIMIT, deadline);
    let Some(output) = listed.ok().filter(|output| output.status.success()) else {
        return Vec::new();
    };
    let own = [
        crate::lane_keeper::current_branch(repo, deadline),
        push_ref
            .and_then(|name| name.strip_prefix("refs/heads/"))
            .map(str::to_owned),
    ];
    let items = LaneKeys::new(keys, deadline);
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|reference| {
            let name = reference.strip_prefix("refs/remotes/")?;
            let (_, branch) = name.split_once('/')?;
            if branch == "HEAD" || own.iter().flatten().any(|own| own == branch) {
                return None;
            }
            let feeder = lane::feeder_slug(branch);
            let words = feeder.is_none().then(|| tokens(branch));
            let held: Vec<String> = keys
                .iter()
                .filter(|key| match feeder {
                    Some(slug) => items.matches(slug, key),
                    None => words.as_ref().is_some_and(|words| holds(words, key)),
                })
                .cloned()
                .collect();
            (!held.is_empty()).then(|| Lane {
                name: name.to_owned(),
                keys: held,
                source: "branch",
            })
        })
        .collect()
}
