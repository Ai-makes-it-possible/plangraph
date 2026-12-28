//! Bounded Git evidence for Cargo target cleanup and the automatic reaper.
use std::{
    fs::File,
    io,
    path::Path,
    process::Output,
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
use std::io::{BufRead, BufReader, Seek, Write};

/// Limit each Git query by the remaining cleanup window and its operation cap.
fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .map(|time| time.min(Duration::from_secs(30)))
        .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))
}

/// Capture bounded Git output, including an unsuccessful exit status.
pub(crate) fn git_status(
    tree: &Path,
    args: &[&str],
    deadline: Instant,
    input: Option<File>,
) -> io::Result<Output> {
    let mut git = crate::workspace_resolver::git_command(tree);
    git.args(args);
    if let Some(input) = input {
        git.stdin(input);
    }
    crate::host_command::capture_with_stdin(&mut git, Instant::now() + remaining(deadline)?)
}

/// Distinguish detached HEAD from an unavailable Git probe.
#[cfg(target_os = "linux")]
pub(crate) fn checked_branch(clone: &Path, deadline: Instant) -> io::Result<Option<String>> {
    let output = git_status(clone, &["symbolic-ref", "--quiet", "HEAD"], deadline, None)?;
    match output.status.code() {
        Some(0) => {
            let text = String::from_utf8(output.stdout).map_err(io::Error::other)?;
            text.trim_end_matches('\n')
                .strip_prefix("refs/heads/")
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .map(Some)
                .ok_or_else(|| io::Error::other("missing checked-out branch"))
        }
        Some(1) => Ok(None),
        _ => Err(io::Error::other(format!(
            "git symbolic-ref: {}",
            output.status
        ))),
    }
}

/// Resolve the checkout commit, distinguishing an unborn branch from a broken HEAD.
#[cfg(target_os = "linux")]
pub(crate) fn checkout_head(
    tree: &Path,
    branch: &str,
    end: Instant,
) -> io::Result<Option<Vec<u8>>> {
    let output = git_status(
        tree,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
        end,
        None,
    )?;
    if output.status.success() {
        let oid = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
        return if valid_oid(oid) {
            Ok(Some(oid.to_vec()))
        } else {
            Err(io::Error::other("missing or invalid checkout object id"))
        };
    }
    if output.status.code() == Some(1) {
        let branch_ref = format!("refs/heads/{branch}");
        let reference = git_status(
            tree,
            &["show-ref", "--verify", "--quiet", &branch_ref],
            end,
            None,
        )?;
        if reference.status.code() == Some(1) {
            return Ok(None);
        }
    }
    Err(io::Error::other(format!(
        "git rev-parse: {}",
        output.status
    )))
}

/// Read the effective fetch URL, with an absent or empty origin treated as local ineligibility.
#[cfg(target_os = "linux")]
pub(crate) fn fetch_origin(tree: &Path, end: Instant) -> io::Result<Option<Vec<u8>>> {
    let output = git_status(tree, &["remote", "get-url", "origin"], end, None)?;
    match output.status.code() {
        Some(0) => {
            Ok((!output.stdout.iter().all(u8::is_ascii_whitespace)).then_some(output.stdout))
        }
        Some(2) => Ok(None),
        _ => Err(io::Error::other(format!("git remote: {}", output.status))),
    }
}

/// Run a bounded Git probe and refuse unsuccessful status.
pub(crate) fn git_until(tree: &Path, args: &[&str], deadline: Instant) -> io::Result<Vec<u8>> {
    let command = args
        .first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing Git subcommand"))?;
    let output = git_status(tree, args, deadline, None)?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "git {command}: {}",
            output.status
        )));
    }
    Ok(output.stdout)
}

/// Consume a potentially large Git advertisement from a file.
#[cfg(target_os = "linux")]
fn git_file(
    tree: &Path,
    args: &[&str],
    deadline: Instant,
    decode: impl FnOnce(File) -> io::Result<()>,
) -> io::Result<()> {
    crate::host_command::output_file_before(
        crate::workspace_resolver::git_command(tree).args(args),
        Duration::from_secs(30),
        Some(deadline),
        decode,
    )
}

/// Stream origin's advertised commits to revision-argument input.
#[cfg(target_os = "linux")]
pub(crate) fn advertised_origin_tips(tree: &Path, end: Instant) -> io::Result<Option<File>> {
    let mut tips = tempfile::tempfile()?;
    let mut count = 0;
    git_file(tree, &["ls-remote", "origin"], end, |advertised| {
        count = advertised_tips(BufReader::new(advertised), &mut tips, end)?;
        Ok(())
    })?;
    tips.rewind()?;
    Ok((count > 0).then_some(tips))
}

/// Validate complete Git SHA-1 or SHA-256 object IDs.
#[cfg(target_os = "linux")]
pub(crate) fn valid_oid(oid: &[u8]) -> bool {
    matches!(oid.len(), 40 | 64) && oid.iter().all(u8::is_ascii_hexdigit)
}

/// Stream validated negative tips to Git's stdin without a stdout or argument-size ceiling.
#[cfg(target_os = "linux")]
fn advertised_tips(
    mut advertised: impl BufRead,
    tips: &mut impl Write,
    end: Instant,
) -> io::Result<usize> {
    let mut count = 0;
    let mut row = Vec::new();
    while advertised.read_until(b'\n', &mut row)? != 0 {
        if Instant::now() >= end {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let record = row.strip_suffix(b"\n").unwrap_or(&row);
        let tab = record
            .iter()
            .position(|&byte| byte == b'\t')
            .ok_or_else(|| io::Error::other("invalid remote ref"))?;
        let sha = &record[..tab];
        if !valid_oid(sha) {
            return Err(io::Error::other("invalid remote object id"));
        }
        if tab + 1 == record.len() {
            return Err(io::Error::other("invalid remote ref"));
        }
        tips.write_all(b"^")?;
        tips.write_all(sha)?;
        tips.write_all(b"\n")?;
        count += 1;
        row.clear();
    }
    Ok(count)
}

/// Confirm the top level, Git directory and common directory all belong to this clone.
#[cfg(target_os = "linux")]
pub(crate) fn standalone_checkout(tree: &Path, end: Instant) -> io::Result<bool> {
    use std::os::unix::ffi::OsStrExt;
    let git = tree.join(".git");
    let identity = git_until(
        tree,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--absolute-git-dir",
            "--git-common-dir",
        ],
        end,
    )?;
    let mut paths = identity
        .strip_suffix(b"\n")
        .unwrap_or(&identity)
        .split(|&byte| byte == b'\n');
    Ok(paths.next() == Some(tree.as_os_str().as_bytes())
        && paths.next() == Some(git.as_os_str().as_bytes())
        && paths.next() == Some(git.as_os_str().as_bytes())
        && paths.next().is_none())
}

/// Refuse index flags that allow Git status to omit locally modified files.
#[cfg(target_os = "linux")]
pub(crate) fn index_exposes_changes(tree: &Path, end: Instant) -> io::Result<bool> {
    let mut visible = true;
    git_file(tree, &["ls-files", "-v", "-z"], end, |entries| {
        let mut entries = BufReader::new(entries);
        let mut row = Vec::new();
        while entries.read_until(0, &mut row)? != 0 {
            remaining(end)?;
            if row[0] == b'S' || row[0].is_ascii_lowercase() {
                visible = false;
                break;
            }
            row.clear();
        }
        Ok(())
    })?;
    Ok(visible)
}

/// Check that the standard worktree Cargo target contains only ignored, untracked files.
pub fn ignored_rust_target(tree: &Path, deadline: Instant) -> io::Result<bool> {
    ignored_target(tree, "rust/target", deadline)
}

/// Verify the Cargo marker and the ignore rule in the checkout that owns this output.
#[cfg(target_os = "linux")]
pub(crate) fn ignored_cargo_output(
    checkout: &Path,
    original: &Path,
    path: &Path,
    end: Instant,
) -> io::Result<bool> {
    let Some(relative) = original.strip_prefix(checkout).ok().and_then(Path::to_str) else {
        return Ok(false);
    };
    if !crate::private_targets::has_cache_tag(path) {
        return Ok(false);
    }
    let linked = checkout
        .join(".git")
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_file());
    let same_checkout = if linked {
        let top = git_until(checkout, &["rev-parse", "--show-toplevel"], end)?;
        top.strip_suffix(b"\n") == Some(checkout.as_os_str().as_encoded_bytes())
    } else {
        standalone_checkout(checkout, end)?
    };
    if !same_checkout {
        return Ok(false);
    }
    if path == original {
        return ignored_target(checkout, relative, end);
    }
    // The rename receipt binds the parked inode to its previously checked original path.
    let relative = format!("{relative}/");
    let ignored = git_status(
        checkout,
        &["check-ignore", "--no-index", "--quiet", "--", &relative],
        end,
        None,
    )?;
    Ok(ignored.status.success()
        && git_until(
            checkout,
            &[
                "--literal-pathspecs",
                "ls-files",
                "--cached",
                "--",
                &relative,
            ],
            end,
        )?
        .is_empty())
}

/// Check the ignore boundary and the contents of the requested in-checkout target.
pub(crate) fn ignored_target(tree: &Path, relative: &str, deadline: Instant) -> io::Result<bool> {
    let git = |args: &[&str]| git_until(tree, args, deadline);
    let relative = format!("{relative}/");
    let ignored = git(&[
        "--literal-pathspecs",
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "-z",
        "--",
        &relative,
    ])?;
    Ok(ignored == format!("{relative}\0").as_bytes()
        && git(&[
            "--literal-pathspecs",
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            &relative,
        ])?
        .is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stream advertisements larger than the normal Git capture limit, refusing invalid IDs.
    #[test]
    #[cfg(target_os = "linux")]
    fn hand_writer_remote_advertisements_validate_each_id() {
        let end = Instant::now() + Duration::from_secs(10);
        let mut tips = Vec::new();
        let row = format!("{}\trefs/pull/1/head\n", "a".repeat(40));
        let advertised = row.repeat(25_000);
        assert!(advertised.len() > 1 << 20);
        assert_eq!(
            advertised_tips(advertised.as_bytes(), &mut tips, end).unwrap(),
            25_000
        );
        assert_eq!(advertised_tips(b"".as_slice(), &mut tips, end).unwrap(), 0);
        let mut raw_ref = format!("{}\trefs/heads/", "b".repeat(40)).into_bytes();
        raw_ref.extend_from_slice(b"\xff\n");
        let mut negative = Vec::new();
        assert_eq!(
            advertised_tips(raw_ref.as_slice(), &mut negative, end).unwrap(),
            1
        );
        assert_eq!(negative, format!("^{}\n", "b".repeat(40)).as_bytes());
        let error =
            advertised_tips(b"invalid\trefs/heads/main\n".as_slice(), &mut tips, end).unwrap_err();
        assert_eq!(error.to_string(), "invalid remote object id");
    }

    /// Only a detached HEAD maps to the no-branch diagnostic.
    #[test]
    #[cfg(target_os = "linux")]
    fn hand_writer_branch_probe_preserves_tool_errors() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        let timeout = checked_branch(path, Instant::now()).unwrap_err();
        assert_eq!(timeout.kind(), io::ErrorKind::TimedOut);
        let error = checked_branch(path, Instant::now() + Duration::from_secs(5)).unwrap_err();
        assert!(
            error.to_string().starts_with("git symbolic-ref:"),
            "{error}"
        );
        for args in [
            &["init", "-b", "main"][..],
            &["commit", "--allow-empty", "-m", "seed"],
            &["checkout", "--detach"],
        ] {
            let output = crate::git_test_support::command(path)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
        }
        let detached = checked_branch(path, Instant::now() + Duration::from_secs(5)).unwrap();
        assert_eq!(detached, None);
    }

    /// An empty invocation returns an input error instead of panicking.
    #[test]
    fn git_until_rejects_empty_arguments() {
        let temp = tempfile::tempdir().unwrap();
        let error =
            git_until(temp.path(), &[], Instant::now() + Duration::from_secs(5)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}
