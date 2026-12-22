//! The lock audit hook and the recording `git` and `gh` the fixture puts on `PATH`.
use super::super::super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw,
};
use std::path::Path;

pub(super) static AUDIT: MethodDef = method(c"test_lock_audit", audit);

/// Record every process or connection started by a thread that keeps others waiting for the
/// request lock: its owner, or a pool worker the owner waits for. Background refresh threads
/// run beside a request and hold nothing.
unsafe extern "C" fn audit(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let event = py.decode(&args.tuple_at(0)?)?;
        if ["subprocess.Popen", "os.posix_spawn", "socket.connect"].contains(&event.as_str()) {
            let lock = data.tuple_at(0)?.attr("_lock")?;
            let builtins = py.module("builtins")?;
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
                let seen = builtins.method("repr", &[&args])?;
                data.tuple_at(1)?.method("append", &[&seen])?;
            }
        }
        builtins_none(py).map(Some)
    })
}

fn builtins_none(py: &Python) -> super::super::Result<Object<'_>> {
    py.module("builtins")?.attr("None")
}

/// Log the call, delay a fetch by one second and wait while a gate names this subcommand.
pub(super) fn fake_git(real: &Path) -> String {
    format!(
        "#!/bin/sh\ndir=$(dirname \"$0\")\nprintf '%s\\n' \"$*\" >> \"$dir/calls\"\n\
         case \" $* \" in *\" fetch \"*) sleep 1 ;; esac\n\
         if [ -f \"$dir/gate\" ]; then\n  case \" $* \" in *\" $(cat \"$dir/gate\") \"*)\n\
             : > \"$dir/waiting\"\n    n=0\n\
             while [ -f \"$dir/gate\" ] && [ $n -lt 300 ]; do sleep 0.05; n=$((n+1)); done ;;\n\
         esac\nfi\nexec {} \"$@\"\n",
        real.display()
    )
}

pub(super) const FAKE_GH: &str =
    "#!/bin/sh\nprintf 'gh %s\\n' \"$*\" >> \"$(dirname \"$0\")/calls\"\nexit 1\n";
