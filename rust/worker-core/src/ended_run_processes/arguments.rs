//! Interpret only caller-owned options that identify a process's workspace.
use std::{
    ffi::{OsStr, OsString},
    path::Path,
};

#[derive(Clone, Copy)]
enum OptionKind {
    Values(usize),
    Directory,
}

/// Read cwd options up to the wrapper's command, prompt, or explicit option terminator.
pub(super) fn cwd<'a>(program: &str, argv: &'a [OsString]) -> Result<Option<&'a Path>, ()> {
    let args = match program {
        "bwrap" => argv.get(1..).ok_or(())?,
        "codex" if argv.get(1).is_some_and(|arg| arg == "exec") => &argv[2..],
        _ => return Ok(None),
    };
    let mut args = args.iter().map(OsString::as_os_str);
    let mut directory = None;
    while let Some(option) = args.next() {
        let option = option.to_str().ok_or(())?;
        if option == "--" {
            break;
        }
        if !option.starts_with('-') || option == "-" {
            // Codex can parse options after positionals. A possible override
            // beyond the recognized prefix invalidates that prefix as evidence.
            if program == "codex"
                && args.take_while(|arg| *arg != "--").any(|arg| {
                    arg.to_str().is_some_and(|arg| {
                        arg == "--cd" || arg.starts_with("--cd=") || arg.starts_with("-C")
                    })
                })
            {
                return Err(());
            }
            break;
        }
        let (name, attached) = option
            .split_once('=')
            .map_or((option, None), |(name, value)| {
                (name, Some(OsStr::new(value)))
            });
        if program == "bwrap" && attached.is_some() {
            return Err(());
        }
        let kind = if program == "bwrap" {
            bwrap_option(name)
        } else {
            codex_option(name)
        }
        .ok_or(())?;
        match kind {
            OptionKind::Directory => {
                let path = Path::new(attached.or_else(|| args.next()).ok_or(())?);
                if !path.is_absolute() || directory.is_some_and(|current| current != path) {
                    return Err(());
                }
                directory = Some(path);
            }
            OptionKind::Values(count) => {
                if let Some(value) = attached {
                    if count != 1 || value.is_empty() {
                        return Err(());
                    }
                } else {
                    for _ in 0..count {
                        if args.next().is_none_or(|arg| arg == "--") {
                            return Err(());
                        }
                    }
                }
            }
        }
    }
    Ok(directory)
}

/// Keep Bubblewrap option values out of the command/argument boundary scan.
fn bwrap_option(option: &str) -> Option<OptionKind> {
    let kind = match option {
        "--chdir" => OptionKind::Directory,
        "--argv0" | "--userns" | "--userns2" | "--pidns" | "--uid" | "--gid" | "--hostname"
        | "--unsetenv" | "--lock-file" | "--sync-fd" | "--remount-ro" | "--exec-label"
        | "--file-label" | "--proc" | "--dev" | "--tmpfs" | "--mqueue" | "--dir" | "--seccomp"
        | "--add-seccomp-fd" | "--block-fd" | "--userns-block-fd" | "--info-fd"
        | "--json-status-fd" | "--cap-add" | "--cap-drop" | "--perms" | "--size" => {
            OptionKind::Values(1)
        }
        "--setenv" | "--bind" | "--bind-try" | "--dev-bind" | "--dev-bind-try" | "--ro-bind"
        | "--ro-bind-try" | "--bind-fd" | "--ro-bind-fd" | "--file" | "--bind-data"
        | "--ro-bind-data" | "--symlink" | "--chmod" => OptionKind::Values(2),
        "--unshare-all"
        | "--share-net"
        | "--unshare-user"
        | "--unshare-user-try"
        | "--unshare-ipc"
        | "--unshare-pid"
        | "--unshare-net"
        | "--unshare-uts"
        | "--unshare-cgroup"
        | "--unshare-cgroup-try"
        | "--disable-userns"
        | "--assert-userns-disabled"
        | "--clearenv"
        | "--new-session"
        | "--die-with-parent"
        | "--as-pid-1" => OptionKind::Values(0),
        // An args FD can introduce options that the process inventory cannot see.
        _ => return None,
    };
    Some(kind)
}

/// Recognize exec options before its prompt or subcommand.
fn codex_option(option: &str) -> Option<OptionKind> {
    let kind = match option {
        "--cd" | "-C" => OptionKind::Directory,
        "-c"
        | "--config"
        | "--enable"
        | "--disable"
        | "--env"
        | "--remote"
        | "--remote-auth-token-env"
        | "-m"
        | "--model"
        | "--local-provider"
        | "-p"
        | "--profile"
        | "-s"
        | "--sandbox"
        | "--add-dir"
        | "--thread-source"
        | "--cyber-access-program"
        | "--output-schema"
        | "--color"
        | "-o"
        | "--output-last-message" => OptionKind::Values(1),
        "--json"
        | "--skip-git-repo-check"
        | "--ephemeral"
        | "--full-auto"
        | "--strict-config"
        | "--oss"
        | "--worktree"
        | "--cloud"
        | "--approve-for-me" => OptionKind::Values(0),
        _ => return None,
    };
    Some(kind)
}

/// Find an explicit follow flag and a single file operand, respecting the terminator.
pub(super) fn followed_file(argv: &[OsString]) -> Option<&Path> {
    let mut args = argv.get(1..)?.iter();
    let mut follow = false;
    let mut options = true;
    let mut file = None;
    while let Some(arg) = args.next() {
        let name = arg.to_str()?;
        if options && name.starts_with('-') {
            match name {
                "--" => options = false,
                "-f" | "-F" | "--follow" | "--follow=name" | "--follow=descriptor" => follow = true,
                "--retry" | "-q" | "--quiet" | "-v" | "--verbose" => (),
                "-n"
                | "-c"
                | "--lines"
                | "--bytes"
                | "--pid"
                | "--sleep-interval"
                | "--max-unchanged-stats" => {
                    args.next().filter(|arg| *arg != "--")?;
                }
                _ if name.starts_with("--lines=")
                    || name.starts_with("--bytes=")
                    || name.starts_with("--pid=")
                    || name.starts_with("--sleep-interval=")
                    || name.starts_with("--max-unchanged-stats=")
                    || name
                        .strip_prefix("-n")
                        .or_else(|| name.strip_prefix("-c"))
                        .is_some_and(|value| {
                            !value.is_empty()
                                && value
                                    .bytes()
                                    .all(|b| b.is_ascii_digit() || b == b'+' || b == b'-')
                        }) => {}
                _ => return None,
            }
        } else if file.replace(Path::new(arg)).is_some() {
            return None;
        }
    }
    file.filter(|path| follow && path.is_absolute())
}
