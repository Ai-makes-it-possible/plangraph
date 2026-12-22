//! The lock audit hook and the recording `git` and `gh` the fixture puts on `PATH`.
use super::super::super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw,
};
use std::path::Path;

pub(super) static AUDIT: MethodDef = method(c"test_lock_audit", audit);

/// Keep every process or connection the interpreter starts, and apart those started by a thread
/// that makes others wait for the request lock: its owner, or a pool worker the owner waits for.
unsafe extern "C" fn audit(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let event = py.decode(&args.tuple_at(0)?)?;
        if ["subprocess.Popen", "os.posix_spawn", "socket.connect"].contains(&event.as_str()) {
            let builtins = py.module("builtins")?;
            let seen = builtins.method("repr", &[&args])?;
            if event != "os.posix_spawn" {
                data.tuple_at(2)?.method("append", &[&seen])?;
            }
            let lock = data.tuple_at(0)?.attr("_lock")?;
            let current = py.module("threading")?.method("current_thread", &[])?;
            let worker = py
                .decode(&current.attr("name")?)?
                .starts_with("ThreadPoolExecutor");
            let held = lock.method("_is_owned", &[])?.truth()?
                || worker && {
                    let taken = lock
                        .method("acquire", &[&builtins.attr("False")?])?
                        .truth()?;
                    if taken {
                        lock.method("release", &[])?;
                    }
                    !taken
                };
            if held {
                data.tuple_at(1)?.method("append", &[&seen])?;
            }
        }
        none(py).map(Some)
    })
}

fn none(py: &Python) -> super::super::super::Result<Object<'_>> {
    py.module("builtins")?.attr("None")
}

/// Log `subcommand<TAB>arguments`, delay a fetch by one second, hold the first call of a gated
/// subcommand until the gate goes, and keep a push to GitHub on this machine.
pub(super) fn fake_git(real: &Path) -> String {
    let real = real.display().to_string().replace('\'', r"'\''");
    format!(
        r#"#!/bin/sh
dir=$(dirname "$0")
subcommand() {{
  while [ $# -gt 0 ]; do
    case $1 in -C|-c) shift 2 ;; -*) shift ;; *) printf '%s' "$1"; return ;; esac
  done
}}
sub=$(subcommand "$@")
printf '%s\t%s\n' "$sub" "$*" >> "$dir/calls"
if [ "$sub" = fetch ]; then sleep 1; fi
if [ "$sub" = push ]; then case "$*" in *https://github.com/*) exit 0 ;; esac; fi
if [ -f "$dir/gate" ] && [ "$(cat "$dir/gate")" = "$sub" ] && mkdir "$dir/waiting" 2>/dev/null; then
  n=0
  while [ -f "$dir/gate" ] && [ $n -lt 400 ]; do sleep 0.05; n=$((n+1)); done
fi
exec '{real}' "$@"
"#
    )
}

/// Accept every spawn route, as the installed `pg-spawnd` would a valid one.
pub(super) const FAKE_SPAWND: &str =
    "#!/bin/sh\n[ \"$1\" = validate-attempt-route ] && exec cat\nexit 1\n";

pub(super) const FAKE_GH: &str =
    "#!/bin/sh\nprintf 'gh\\t%s\\n' \"$*\" >> \"$(dirname \"$0\")/calls\"\nexit 1\n";
