//! Retire old local names after the approval report, using the same live authorities.
mod local_locks;

use crate::{
    cleanup_policy::Policy,
    disk_hygiene::{Guards, GIT_LIMIT},
    host_command, host_link, lane_delete,
    sweep_facts::{self, Claims, Pull},
    workspace_resolver::git_command,
};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, BufRead as _, BufReader, Seek as _, Write as _},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const HEADS: &str = "refs/heads/";
const MAIN: &str = "refs/remotes/origin/main";
const STATUS: &str =
    "%(if)%(symref)%(then)symbolic%(end)%(if)%(worktreepath)%(then)checked out%(end)";
const LOCK_BUDGET: Duration = Duration::from_secs(2);

/// Use the sweep's bounded Git reads and reject warnings about incomplete evidence.
fn git(repo: &Path, args: &[&str], end: Option<Instant>) -> io::Result<String> {
    let mut cmd = git_command(repo);
    let out =
        host_command::capture_before(cmd.arg("--no-replace-objects").args(args), GIT_LIMIT, end)?;
    if !out.status.success() || !out.stderr.is_empty() {
        return Err(io::Error::other(format!(
            "git {}: {}",
            args[0],
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    String::from_utf8(out.stdout).map_err(io::Error::other)
}

/// Read branch inventories line by line from the completed command's output file.
fn refs(
    repo: &Path,
    args: &[&str],
    mut row: impl FnMut(String) -> io::Result<()>,
) -> io::Result<()> {
    host_command::output_file(
        git_command(repo).arg("--no-replace-objects").args(args),
        GIT_LIMIT,
        |file| BufReader::new(file).lines().try_for_each(|line| row(line?)),
    )
}

struct Candidate {
    name: String,
    tip: String,
    committed: i64,
}

impl Candidate {
    /// Verify the latest change date and every old and new object in the reflog.
    fn reflog(
        &self,
        repo: &Path,
        common: &Path,
        cutoff: i64,
        end: Option<Instant>,
    ) -> io::Result<()> {
        let log = common.join("logs").join(&self.name);
        let mut changed = self.committed;
        let mut last = None;
        let mut tips = BTreeSet::new();
        match log.symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                let mut log = BufReader::new(fs::File::open(log)?);
                let mut line = String::new();
                while log.read_line(&mut line)? != 0 {
                    if end.is_some_and(|end| Instant::now() >= end) {
                        return Err(io::Error::other("worktree lock budget expired"));
                    }
                    let invalid = || io::Error::other("invalid branch reflog");
                    let record = line.strip_suffix('\n').ok_or_else(invalid)?;
                    let (header, _) = record.split_once('\t').ok_or_else(invalid)?;
                    let (old, rest) = header.split_once(' ').ok_or_else(invalid)?;
                    let (new, identity) = rest.split_once(' ').ok_or_else(invalid)?;
                    let (_, date) = identity.rsplit_once("> ").ok_or_else(invalid)?;
                    let (seconds, zone) = date.split_once(' ').ok_or_else(invalid)?;
                    changed = seconds.parse().map_err(|_| invalid())?;
                    if zone.len() != 5
                        || !lane_delete::valid_sha(old)
                        || !lane_delete::valid_sha(new)
                    {
                        return Err(invalid());
                    }
                    last = Some(new.to_owned());
                    tips.extend(
                        [old, new]
                            .into_iter()
                            .filter(|sha| *sha != self.tip && sha.bytes().any(|byte| byte != b'0'))
                            .map(str::to_owned),
                    );
                    line.clear();
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
            Ok(_) => return Err(io::Error::other("unsafe branch reflog")),
        }
        if last.is_some_and(|last| last != self.tip) || changed >= cutoff {
            return Err(io::Error::other("recent or changed branch reflog"));
        }
        if !tips.is_empty() {
            let mut input = tempfile::tempfile()?;
            for tip in tips {
                writeln!(input, "{tip}")?;
            }
            input.rewind()?;
            let status = host_command::capture_with_stdin(
                git_command(repo)
                    .args([
                        "--no-replace-objects",
                        "rev-list",
                        "--max-count=1",
                        "--stdin",
                        "--not",
                        MAIN,
                    ])
                    .stdin(input),
                end.unwrap_or_else(|| Instant::now() + GIT_LIMIT),
            )?;
            if !status.status.success() || !status.stdout.is_empty() || !status.stderr.is_empty() {
                return Err(io::Error::other(
                    "branch reflog may contain commits missing from origin/main",
                ));
            }
        }
        Ok(())
    }

    /// Read the same named pull evidence used by the existing sweep.
    fn pulls(&self, repo: &Path, origin: &[u8]) -> io::Result<Vec<Pull>> {
        sweep_facts::origin_branch_pulls(repo, &self.name[HEADS.len()..], origin)
    }

    /// Apply the shared protected-name and claims rules before looking up PRs.
    fn unprotected(&self, options: &super::Options<'_>, claims: &Claims) -> io::Result<()> {
        let short = &self.name[HEADS.len()..];
        let pins = options.state.join("local-branch-pins.txt");
        let pins = match fs::read_to_string(pins) {
            Ok(pins) => pins,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        };
        if !lane_delete::is_deletable_branch(&self.name)
            || !(lane_delete::is_work_branch(&self.name) || lane_delete::is_lane_ref(&self.name))
            || pins
                .lines()
                .map(str::trim)
                .any(|name| name == short || name == self.name)
        {
            return Err(io::Error::other("protected name"));
        }
        if claims.names_branch(&self.name) || claims.unbound_runs > 0 {
            return Err(io::Error::other("claimed or unbound keeper run"));
        }
        Ok(())
    }

    /// Identify the merged pull for a tip already verified to be contained in main.
    fn merged_pr(&self, pulls: &[Pull]) -> io::Result<u64> {
        if sweep_facts::has_open_pull(Some(&self.name), &self.tip, pulls) {
            return Err(io::Error::other("open pull request"));
        }
        sweep_facts::merged_pull(&self.tip, pulls)
            .map(|pull| pull.number)
            .ok_or_else(|| io::Error::other("no merged pull request at this tip"))
    }
}

/// Verify the repository-wide protections for preview and again at apply.
fn repo_protected(options: &super::Options<'_>, end: Option<Instant>) -> io::Result<bool> {
    Ok(
        Guards::load(options.pins, options.state)?.pin_protects(options.repo)
            || Policy::load()?.protects_repo_until(options.repo, end)?,
    )
}

/// Plan a complete restore table, then rejudge at most one ref per lock acquisition.
fn sweep(options: &super::Options<'_>, total: usize, removed: &mut usize) -> io::Result<()> {
    let repo = options.repo;
    if repo_protected(options, None)? {
        println!("local-branch-sweep kept all: protected repository");
        return Ok(());
    }
    let common = PathBuf::from(
        git(
            repo,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            None,
        )?
        .trim_end(),
    );
    if common.join("reftable").try_exists()? {
        return Err(io::Error::other("reftable reflogs are unsupported"));
    }
    let main = git(repo, &["rev-parse", "--verify", MAIN], None)?;
    let main = main.trim();
    let origin = git(repo, &["remote", "get-url", "origin"], None)?;
    let origin = origin.trim_end().as_bytes();
    let cutoff = chrono::Utc::now().timestamp() - 3 * 86_400;
    let claims = Claims::read(options.state, options.claims_reader);
    let mut restore = String::new();
    let mut candidates = Vec::new();
    let mut merged = 0;
    let fields = format!("--format=%(refname)%09%(objectname)%09%(committerdate:unix)%09{STATUS}");
    refs(
        repo,
        &["for-each-ref", "--merged", main, &fields, HEADS],
        |row| {
            merged += 1;
            let mut fields = row.split('\t');
            let [Some(name), Some(tip), Some(committed), Some(status)] =
                std::array::from_fn(|_| fields.next())
            else {
                return Err(io::Error::other("incomplete branch inventory"));
            };
            let Ok(committed) = committed.parse() else {
                println!("local-branch-sweep kept {name}: unavailable commit date");
                return Ok(());
            };
            let candidate = Candidate {
                name: name.into(),
                tip: tip.into(),
                committed,
            };
            let plan = (|| {
                if !status.is_empty() {
                    return Err(io::Error::other(status.to_owned()));
                }
                if !name.starts_with(HEADS) || !lane_delete::valid_sha(tip) {
                    return Err(io::Error::other("invalid branch"));
                }
                local_locks::check(&common, name)?;
                candidate.reflog(repo, &common, cutoff, None)?;
                let claims = claims
                    .as_ref()
                    .map_err(|error| io::Error::other(error.to_string()))?;
                candidate.unprotected(options, claims)?;
                let pulls = candidate.pulls(repo, origin)?;
                candidate.merged_pr(&pulls)
            })();
            match plan {
                Ok(pr) if options.apply => {
                    let tree = pg_reap::Worktree {
                        path: "-".into(),
                        branch: Some(name.into()),
                        head: tip.into(),
                        ..Default::default()
                    };
                    restore.push_str(&super::restore_row(repo, &tree, Some(pr)));
                    candidates.push((candidate, pr));
                }
                Ok(_) => println!("local-branch-sweep would-remove {name}"),
                Err(error) => println!("local-branch-sweep kept {name}: {error}"),
            }
            Ok(())
        },
    )?;
    if total > merged {
        println!(
            "local-branch-sweep kept {} names: tip not proven in origin/main",
            total - merged
        );
    }
    if candidates.is_empty() {
        return Ok(());
    }
    super::save_restore(options.state, &restore)?;
    let mut incomplete = None;
    for (candidate, pr) in candidates {
        let result = (|| {
            // Fetch network authority before taking any lock used by a creator.
            let pulls = candidate.pulls(repo, origin)?;
            let claims = Claims::read(options.state, options.claims_reader)?;
            let _native = local_locks::try_native(&common)?;
            let end = Instant::now() + LOCK_BUDGET;
            let _legacy = local_locks::legacy(options)?;
            let _checkout = local_locks::checkout(&common)?;
            candidate.unprotected(options, &claims)?;
            if repo_protected(options, Some(end))?
                || git(repo, &["remote", "get-url", "origin"], Some(end))?
                    .trim_end()
                    .as_bytes()
                    != origin
                || candidate.merged_pr(&pulls)? != pr
            {
                return Err(io::Error::other(
                    "repository protection or pull evidence changed",
                ));
            }
            local_locks::delete(repo, &candidate.name, &candidate.tip, main, end, || {
                local_locks::check(&common, &candidate.name)?;
                let status = format!("--format={STATUS}");
                let row = git(repo, &["for-each-ref", &status, &candidate.name], Some(end))?;
                if row != "\n" {
                    return Err(io::Error::other(
                        "branch became symbolic, ambiguous or checked out",
                    ));
                }
                candidate.reflog(repo, &common, cutoff, Some(end))
            })
        })();
        match result {
            Ok(()) => {
                *removed += 1;
                println!("local-branch-sweep removed {}", candidate.name);
            }
            Err(error) => {
                println!("local-branch-sweep kept {}: {error}", candidate.name);
                incomplete.get_or_insert(error);
            }
        }
    }
    incomplete.map_or(Ok(()), Err)
}

/// Run the scheduled pass and send branch pressure through the cleaner's outbox.
pub fn run(options: &super::Options<'_>) -> io::Result<()> {
    let repo = options.repo.canonicalize()?;
    let options = super::Options {
        repo: &repo,
        ..*options
    };
    let state = options.state;
    let count = || {
        let mut total = 0;
        refs(
            &repo,
            &["for-each-ref", "--format=%(refname)", HEADS],
            |_| {
                total += 1;
                Ok(())
            },
        )?;
        Ok::<_, io::Error>(total)
    };
    let total = count()?;
    let now = SystemTime::now();
    let mut removed = 0;
    let result = sweep(&options, total, &mut removed);
    let stay = count()?;
    println!("local-branch-sweep total={total} removed={removed} stay={stay}");
    if stay >= 4_500 {
        let started = now.duration_since(UNIX_EPOCH).map_err(io::Error::other)?;
        let host = host_link::disk_hygiene_alert_host()?;
        let event = serde_json::json!({
            "rule": host_link::LOCAL_BRANCH_PRESSURE, "device": repo.metadata()?.dev(),
            "item_key": "plangraph:MERGED-WORKTREE-BRANCH-SWEEP", "stay": stay,
        });
        host_link::enqueue_disk_hygiene(state, started, &host, event)?;
    }
    result
}
