//! The lock audit hook and the recording `git` and `gh` the fixture puts on `PATH`.
use super::super::super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw,
};
use std::path::Path;

pub(super) static AUDIT: MethodDef = method(c"test_lock_audit", audit);

/// The threads that work for a request, and those of the merge scan a row waits for. Other
/// background threads, the snapshot writer among them, belong to no request.
const REQUEST_THREADS: [&str; 4] = [
    "(process_request_thread)",
    "ThreadPoolExecutor",
    "keeper-merge-io",
    "keeper-merge-index",
];

/// Keep every process or connection a request starts, and apart those started while the request
/// lock was held for it: by its owner, or by a pool worker the owner waits for. An entry of the
/// second list reads `hold<TAB>in transaction<TAB>event`.
unsafe extern "C" fn audit(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        // Held by the hook, so an event needs no import: one test hides `builtins`.
        let none = data.tuple_at(4)?;
        let event = py.decode(&args.tuple_at(0)?)?;
        if !["subprocess.Popen", "os.posix_spawn", "socket.connect"].contains(&event.as_str()) {
            return Ok(Some(none));
        }
        let current = py.module("threading")?.method("current_thread", &[])?;
        let thread = py.decode(&current.attr("name")?)?;
        if !REQUEST_THREADS.iter().any(|name| thread.contains(name)) {
            return Ok(Some(none));
        }
        let builtins = py.module("builtins")?;
        let seen = builtins.method("repr", &[&args])?;
        if event != "os.posix_spawn" {
            data.tuple_at(2)?.method("append", &[&seen])?;
        }
        let keeper = data.tuple_at(0)?;
        let lock = keeper.attr("_lock")?;
        let worker =
            thread.starts_with("ThreadPoolExecutor") || thread.starts_with("keeper-merge-io");
        let held = lock.method("_is_owned", &[])?.truth()? || worker && holder_waits(py, &lock)?;
        if held {
            let hold: u64 = keeper.attr("_start")?.decode_json()?;
            let open = data.tuple_at(3)?.attr("in_transaction")?.truth()?;
            let entry = format!("{hold}\t{open}\t{}", py.decode(&seen)?);
            data.tuple_at(1)?.method("append", &[&py.text(&entry)?])?;
        }
        Ok(Some(none))
    })
}

/// Whether the thread that holds the request lock is waiting for a pool.
fn holder_waits(py: &Python, lock: &Object<'_>) -> super::super::super::Result<bool> {
    let builtins = py.module("builtins")?;
    let shown = py.decode(&builtins.method("repr", &[lock])?)?;
    let owner = shown
        .split_once("owner=")
        .and_then(|(_, rest)| rest.split(' ').next())
        .and_then(|owner| owner.parse::<i64>().ok())
        .ok_or("the request lock does not name its owner")?;
    let none = builtins.attr("None")?;
    let frames = py.module("sys")?.method("_current_frames", &[])?;
    let owner = py.json(&owner)?;
    let mut frame = frames.method("get", &[&owner])?;
    while frame.value != none.value {
        let code = frame.attr("f_code")?;
        let file = py.decode(&code.attr("co_filename")?)?;
        let name = py.decode(&code.attr("co_name")?)?;
        if file.contains("concurrent/futures") && name != "submit" {
            return Ok(true);
        }
        frame = frame.attr("f_back")?;
    }
    Ok(false)
}

/// Log `subcommand<TAB>arguments`, delay a fetch by one second and any subcommand by the
/// seconds in its `delay-` file and log `slept` once such a delay has passed, sleep in its own
/// place for a `hang-` file, note the process in `pid-` for either, hold the first call of a gated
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
if [ -f "$dir/hang-$sub" ]; then
  printf '%s' "$$" > "$dir/pid-$sub"
  exec sleep "$(cat "$dir/hang-$sub")"
fi
if [ -f "$dir/delay-$sub" ]; then
  printf '%s' "$$" > "$dir/pid-$sub"
  sleep "$(cat "$dir/delay-$sub")"
  printf 'slept\t%s\n' "$sub" >> "$dir/calls"
elif [ "$sub" = fetch ]; then sleep 1; fi
if [ "$sub" = push ]; then case "$*" in *https://github.com/*) exit 0 ;; esac; fi
if [ -f "$dir/gate" ] && [ "$(cat "$dir/gate")" = "$sub" ] && mkdir "$dir/waiting" 2>/dev/null; then
  n=0
  while [ -f "$dir/gate" ] && [ $n -lt 400 ]; do sleep 0.05; n=$((n+1)); done
fi
exec '{real}' "$@"
"#
    )
}

/// Accept the spawn route the table sends, as the installed `pg-spawnd` would.
pub(super) const FAKE_SPAWND: &str =
    "#!/bin/sh\n[ \"$1\" = validate-attempt-route ] && exec cat\nexit 1\n";

pub(super) const FAKE_GH: &str =
    "#!/bin/sh\nprintf 'gh\\t%s\\n' \"$*\" >> \"$(dirname \"$0\")/calls\"\nexit 1\n";
