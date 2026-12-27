//! Render the script that owns one remote worktree and bundle.

use super::super::config::HostRun;
use super::target_hold::HOLD_FD;
use super::CLIENT_STREAM_FD;

/// Single-quoted for a POSIX shell.
pub fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// A configured remote value goes inside double quotes so `$HOME` expands; refuse anything
/// that could end the quotes or start a command substitution.
pub(super) fn remote_value(key: &str, value: &str) -> Result<String, String> {
    if value.is_empty() || value.contains(['"', '`', '\\', '\n', '\r']) || value.contains("$(") {
        return Err(format!(
            "site config host_run.{key} has characters host-run refuses"
        ));
    }
    Ok(format!("\"{value}\""))
}

#[cfg(all(test, unix))]
mod drive_probe_tests {
    use super::super::remote_free_gb;

    /// The drive probe rejects an invalid configured path before using the remote shell.
    #[test]
    fn review_regression_drive_probe_validates_configured_path() {
        let dir = tempfile::tempdir().unwrap();
        let program = pg_worker_core::executable_test_support::write_ready_script(
            dir.path(),
            "fixture",
            "#!/bin/sh\nIFS= read -r script || exit 0\nprintf 'a b c 2097152 d\\n'\n",
        );
        let prefix = [program.to_string_lossy().into_owned()];
        assert_eq!(remote_free_gb(&prefix, "~/valid drive"), Some(2));
        assert_eq!(remote_free_gb(&prefix, "~/invalid\"drive"), None);
    }
}

pub struct Plan<'a> {
    pub root: &'a str,
    pub name: &'a str,
    /// Commit id or the ref the bundle is fetched into.
    pub git_ref: &'a str,
    /// Remote path of the uploaded bundle, when HEAD is not on the base ref.
    pub bundle: Option<&'a str>,
    pub commands: &'a [String],
    pub full_output: bool,
}

/// The script the host's shell reads on stdin.
pub fn script(cfg: &HostRun, plan: &Plan) -> Result<String, String> {
    script_with_work_root(cfg, plan, None)
}

/// Render remote checkout creation using the destination's own work-root resolver.
pub(super) fn script_with_work_root(
    cfg: &HostRun,
    plan: &Plan,
    project: Option<&str>,
) -> Result<String, String> {
    let (remote, branch) = cfg
        .base
        .split_once('/')
        .filter(|(r, b)| !r.is_empty() && !b.is_empty())
        .ok_or("site config host_run.base must be REMOTE/BRANCH")?;
    let work = remote_value(
        "work_dir",
        &format!("{}/host-run-{}", cfg.work_dir, plan.name),
    );
    let target = remote_value("target_dir", &cfg.target_dir)?;
    let mut path = String::new();
    for dir in &cfg.path_prepend {
        let quoted = remote_value("path_prepend", dir)?;
        path.push_str(quoted.trim_matches('"'));
        path.push(':');
    }
    // A profile checkout may start with $HOME, which the host's shell expands.
    let root = if plan.root.starts_with("$HOME/") {
        remote_value("checkout", plan.root)?
    } else {
        sh_quote(plan.root)
    };
    let mut s = String::from("set -e\n");
    s += &format!(
        "cd {root}\ngit fetch -q {} {}\n",
        sh_quote(remote),
        sh_quote(branch)
    );
    if let Some(bundle) = plan.bundle {
        s += &format!(
            "git fetch -q {} +HEAD:{}\n",
            sh_quote(bundle),
            sh_quote(plan.git_ref)
        );
    }
    // The SSH output can vanish before the shell prints the cancelled step's status.
    s += "cleanup_host_run() {\nset +e\ncleanup_rc=0\nif [ -n \"$L\" ]; then rm -f \"$L\"; fi\ncd \"$HOME\"\n";
    s += &format!(
        "if [ \"$created\" = 1 ]; then PATH=\"{path}$PATH\" plangraph work-root --detach {root} \"$W\" || cleanup_rc=$?; fi\n"
    );
    if let Some(bundle) = plan.bundle {
        s += &format!("git -C {root} update-ref -d {}\n", sh_quote(plan.git_ref));
        s += &format!("rm -f {}\n", sh_quote(bundle));
    }
    s += "return \"$cleanup_rc\"\n}\nL=\ncreated=0\ntrap cleanup_host_run EXIT\ntrap 'exit 1' PIPE\n";
    if let Some(project) = project {
        let project = sh_quote(project);
        let name = sh_quote(&format!("host-run-{}", plan.name));
        // An older resolver rejects the new mode with its usage. Other failures must
        // survive, especially disk admission refusals on a configured destination.
        s += &format!(
            r#"if W=$(PATH="{path}$PATH" plangraph work-root --host-run {project} 2>&1); then
    if [ -n "$W" ]; then W="$W"/{name}; echo 'host-run work root source=host-profile'; fi
else
    rc=$?
    case "$rc:$W" in
        '2:plangraph work-root: usage: plangraph work-root --project '*) W= ;;
        *) printf '%s\n' "$W" >&2; exit "$rc" ;;
    esac
fi
if [ -z "$W" ]; then
"#
        );
        match work {
            Ok(work) => s += &format!("W={work}\necho 'host-run work root source=site-config'\n"),
            Err(error) => s += &format!("printf '%s\\n' {} >&2; exit 2\n", sh_quote(&error)),
        }
        s += "fi\n";
    } else {
        s += &format!("W={}\n", work?);
    }
    s += &format!(
        "PATH=\"{path}$PATH\" plangraph work-root --attach {root} \"$W\" {}\ncreated=1\ncd \"$W\"\n",
        sh_quote(plan.git_ref)
    );
    s += &format!("export CARGO_TARGET_DIR={target} PATH=\"{path}$PATH\"\n");
    s += "export PLANGRAPH_CARGO_TARGET_DIR=\"$CARGO_TARGET_DIR\"\n";
    s +=
        "echo \"host-run HEAD $(git log --oneline -1)\"\nhead=$(git rev-parse HEAD)\nL=$(mktemp)\n";
    let payload = command_list(cfg, plan);
    s += &format!(
        "plangraph host-run --hold-target \"$head\" \"$L\" {CLIENT_STREAM_FD}<&0 <<< {}\n",
        sh_quote(&payload)
    );
    s += "IFS= read -r fails <\"$L\"\ncleanup_host_run || fails=$((fails+1))\ntrap - EXIT\n";
    s += &format!(
        "echo \"host-run done commands={} failed=$fails\"\n[ \"$fails\" = 0 ]\n",
        plan.commands.len()
    );
    Ok(s)
}

/// Render the commands run by the lock-holding shell, leaving the outer shell to clean up Git.
fn command_list(cfg: &HostRun, plan: &Plan) -> String {
    let mut s = String::from("L=$1\nfails=0\n");
    let read_output = if plan.full_output {
        "cat".into()
    } else {
        format!("tail -n {}", cfg.tail_lines)
    };
    for command in plan.commands {
        s += &format!(
            "echo {}\nplangraph host-run --build-step {} {} \"$BASHPID\" >\"$L\" 2>&1 </dev/null\nrc=$?\n{read_output} \"$L\" {HOLD_FD}>&-\necho \"== rc=$rc\"\n[ \"$rc\" = 0 ] || fails=$((fails+1))\n",
            sh_quote(&format!("== {command}")),
            cfg.jobs,
            sh_quote(command),
        );
    }
    s += "printf '%s\\n' \"$fails\" >\"$L\"\n";
    s
}
