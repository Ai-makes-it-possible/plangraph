//! Confirm verbose cleanup from Git's invocation when message bytes are ambiguous.

/// A managed hook can use verbose scissors only when Git's options are observable.
pub(super) fn git_commit_is_verbose() -> bool {
    #[cfg(target_os = "linux")]
    {
        verbose_on_linux().unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Read only the immediate Git parent's invocation and its effective verbose setting.
#[cfg(target_os = "linux")]
fn verbose_on_linux() -> Option<bool> {
    use std::{fs, path::Path, process::Command};

    let status = fs::read_to_string("/proc/self/status").ok()?;
    let parent: u32 = status
        .lines()
        .find_map(|line| line.strip_prefix("PPid:"))?
        .trim()
        .parse()
        .ok()?;
    let process = Path::new("/proc").join(parent.to_string());
    if fs::read_link(process.join("exe")).ok()?.file_name()? != "git" {
        return None;
    }
    let command = fs::read(process.join("cmdline")).ok()?;
    let mut args = command.strip_suffix(b"\0")?.split(|byte| *byte == 0);
    args.next()?;
    // Git global switches precede the subcommand. Don't mistake a value for it.
    loop {
        let arg = args.next()?;
        let mut parts = arg.splitn(2, |byte| *byte == b'=');
        match parts.next()? {
            b"commit" if arg == b"commit" => break,
            b"-c" | b"-C" | b"--git-dir" | b"--work-tree" | b"--namespace" | b"--config-env" => {
                if parts.next().is_none() {
                    args.next()?;
                }
            }
            b"--no-pager"
            | b"--paginate"
            | b"--no-replace-objects"
            | b"--no-optional-locks"
            | b"-p"
            | b"-P" => {}
            _ => return None,
        }
    }
    if let Some(verbose) = commit_verbose_option(args)? {
        return Some(verbose);
    }
    let setting = Command::new("git")
        .args(["config", "--type=bool-or-int", "--get", "commit.verbose"])
        .output()
        .ok()?;
    if !setting.status.success() {
        return None;
    }
    let setting = std::str::from_utf8(&setting.stdout).ok()?.trim();
    Some(setting == "true" || setting.parse::<i32>().is_ok_and(|level| level > 0))
}

/// Read verbosity from ordinary commit options, declining ambiguous or unfamiliar arguments.
#[cfg(target_os = "linux")]
fn commit_verbose_option<'a>(mut args: impl Iterator<Item = &'a [u8]>) -> Option<Option<bool>> {
    let mut verbose = None;
    while let Some(arg) = args.next() {
        if arg == b"--" {
            break;
        }
        if let Some(long) = arg.strip_prefix(b"--") {
            let mut parts = long.splitn(2, |byte| *byte == b'=');
            match parts.next()? {
                b"verbose" if long == b"verbose" => verbose = Some(true),
                b"no-verbose" if long == b"no-verbose" => verbose = Some(false),
                b"message"
                | b"file"
                | b"template"
                | b"fixup"
                | b"squash"
                | b"reuse-message"
                | b"reedit-message"
                | b"author"
                | b"date"
                | b"cleanup"
                | b"trailer"
                | b"pathspec-from-file" => {
                    if parts.next().is_none() {
                        args.next()?;
                    }
                }
                b"edit"
                | b"no-edit"
                | b"amend"
                | b"allow-empty"
                | b"allow-empty-message"
                | b"quiet"
                | b"all"
                | b"include"
                | b"only"
                | b"interactive"
                | b"patch"
                | b"status"
                | b"no-status"
                | b"short"
                | b"signoff"
                | b"no-signoff"
                | b"no-gpg-sign"
                | b"gpg-sign"
                | b"untracked-files"
                | b"no-verify"
                | b"reset-author"
                | b"pathspec-file-nul" => {}
                _ => return None,
            }
        } else {
            let short = arg.strip_prefix(b"-")?;
            for (index, option) in short.iter().enumerate() {
                match option {
                    b'v' => verbose = Some(true),
                    b'e' | b'a' | b'i' | b'o' | b'p' | b'q' | b's' | b'n' => {}
                    b'm' | b'F' | b't' | b'C' | b'c' => {
                        if index + 1 == short.len() {
                            args.next()?;
                        }
                        break;
                    }
                    b'S' | b'u' => break,
                    _ => return None,
                }
            }
        }
    }
    Some(verbose)
}
