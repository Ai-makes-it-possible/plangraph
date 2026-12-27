//! The programs the fake host runs: its daemon and its user service manager.

/// A real executable, so `/proc/<pid>/exe` names the file the manager started. A `seat-<unit>`
/// run is no child of the daemon, as in its own scope; a `busy-<unit>` one is the daemon's work.
/// `ready` answers what the serving process says. A daemon started as `serve` alone is the
/// installed one, which `mute` keeps from answering.
pub(super) const DAEMON: &str = r##"
use std::{env, fs, io::{Read, Write}, os::unix::net::{UnixListener, UnixStream}};
use std::{process::{exit, Command}, thread, time::{Duration, Instant}};
extern "C" { fn prctl(option: i32, a: u64, b: u64, c: u64, d: u64) -> i32; }
fn main() {
    let home = env::var("HOME").unwrap_or_default();
    let flag = |name: &str| fs::metadata(format!("{home}/{name}")).is_ok();
    match env::args().nth(1).as_deref() {
        Some("--version") => {
            let own = fs::read("/proc/self/exe").unwrap();
            let older = own.ends_with(b"an older version");
            println!("pg-spawnd {}", if older { "0.0.9" } else { "0.1.0" });
        }
        Some("serve") => {
            let unit = env::var("UNIT").unwrap_or_default();
            if unit == "pg-spawnd-serve.service" {
                // Every spawner daemon writes down which program it is.
                let own = fs::read("/proc/self/exe").unwrap();
                let old = own.ends_with(b"the previous release");
                let mut ran = fs::OpenOptions::new().create(true).append(true)
                    .open(format!("{home}/ran")).unwrap();
                ran.write_all(if old { b"previous\n" } else { b"installed\n" }).unwrap();
            }
            if flag(&format!("undumpable-{unit}")) {
                unsafe { prctl(4, 0, 0, 0, 0) };
            }
            if flag(&format!("seat-{unit}")) {
                let started = Command::new("/bin/sh")
                    .args(["-c", "/usr/bin/sleep 300 >/dev/null 2>&1 & echo $!"])
                    .output()
                    .unwrap();
                let group = format!("{home}/units/{unit}.cgroup");
                let mut group = fs::OpenOptions::new().create(true).append(true).open(group).unwrap();
                group.write_all(&started.stdout).unwrap();
            }
            let sockets = fs::read_to_string(format!("{home}/sockets")).unwrap();
            let listener = (env::args().count() > 2 || !flag("mute")).then(|| {
                let socket = format!("{sockets}/{unit}.sock");
                let _ = fs::remove_file(&socket);
                let listener = UnixListener::bind(socket).unwrap();
                listener.set_nonblocking(true).unwrap();
                listener
            });
            let end = Instant::now() + Duration::from_secs(300);
            let (mut work, mut up) = (None, false);
            while Instant::now() < end {
                if work.is_none() && flag(&format!("busy-{unit}")) {
                    let child = Command::new("/usr/bin/sleep").arg("300").spawn().unwrap();
                    fs::write(format!("{home}/work-{unit}"), child.id().to_string()).unwrap();
                    work = Some(child);
                }
                if work.as_mut().is_some_and(|child| child.try_wait().unwrap().is_some()) {
                    work = None;
                }
                if let Some(Ok((mut client, _))) = listener.as_ref().map(UnixListener::accept) {
                    let reply = fs::read_to_string(format!("{home}/ready-reply")).unwrap_or_else(|_| {
                        concat!(r#"{"status":"ready","version":"pg-spawnd 0.1.0","checks":{"binary":"ok","#,
                            r#""state":"ok","adapter":"ok","claude":"ok","codex":"ok","agy":"ok","#,
                            r#""opencode":"ok","gateway":"ok"}}"#).into()
                    });
                    // As the real daemon: once its own file is replaced it is stale and unready.
                    let exe = fs::read_link("/proc/self/exe").unwrap();
                    let reply = if exe.to_string_lossy().ends_with(" (deleted)") {
                        reply
                            .replace(r#""binary":"ok""#, r#""binary":"stale""#)
                            .replace(r#""status":"ready""#, r#""status":"unready""#)
                    } else {
                        reply
                    };
                    // As the real `ready`: the receipt names the process that served it.
                    let reply = match reply.trim_end().strip_suffix('}') {
                        Some(open) => format!(r#"{open},"pid":{}}}"#, std::process::id()),
                        None => reply,
                    };
                    let _ = client.write_all(reply.as_bytes());
                }
                if !up {
                    fs::write(format!("{home}/up-{unit}"), "").unwrap();
                    up = true;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        Some("ready") => {
            let mut reply = String::new();
            let sockets = fs::read_to_string(format!("{home}/sockets")).unwrap();
            let socket = format!("{sockets}/pg-spawnd-serve.service.sock");
            let _ = UnixStream::connect(socket).and_then(|mut daemon| {
                daemon.set_read_timeout(Some(Duration::from_secs(5)))?;
                daemon.read_to_string(&mut reply)
            });
            if reply.is_empty() {
                println!(r#"{{"status":"absent","checks":{{"daemon":"absent"}}}}"#);
                exit(2);
            }
            println!("{reply}");
            exit(i32::from(reply.contains("unready")));
        }
        _ => {}
    }
}
"##;

/// Definitions are read from `$HOME/loaded`, which only `daemon-reload` refreshes. A unit with a
/// file under `run/transient` is transient, whatever is installed under its name.
pub(super) const SYSTEMCTL: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/commands"
units="$HOME/units"
transient="$HOME/run/transient"
config="$HOME/.config/systemd/user"
loaded="$HOME/loaded"
alive() {
  [ -f "$units/$1.pid" ] || return 1
  read -r number < "$units/$1.pid"
  [ -f "/proc/$number/stat" ] || return 1
  read -r _ _ state _ < "/proc/$number/stat"
  [ "$state" != Z ]
}
hang() {
  echo $$ >> "$units/asleep"
  exec /usr/bin/sleep 170
}
case "$*" in
  *list-units*--state=running*|*list-units*--all*)
    for file in "$units"/*.pid; do
      name=${file##*/}; name=${name%.pid}
      if alive "$name"; then echo "$name loaded active running fixture"; fi
    done
    exit 0 ;;
esac
verb=$2
unit=
path=
for arg in "$@"; do case "$arg" in *.service) unit=${arg##*/}; path=$arg ;; esac; done
if [ "$verb" = daemon-reload ]; then
  # `reload-hangs`: this one reload never returns.
  if [ -e "$HOME/reload-hangs" ]; then /usr/bin/rm "${HOME:?}/reload-hangs"; hang; fi
  /usr/bin/rm -rf "$loaded"
  /usr/bin/mkdir -p "$loaded/config" "$loaded/transient"
  if [ -d "$config" ]; then /usr/bin/cp -r "$config/." "$loaded/config/"; fi
  /usr/bin/cp -r "$transient/." "$loaded/transient/"
  exit 0
fi
if [ "$verb" = show-environment ]; then echo "XDG_RUNTIME_DIR=$HOME/runtime"; exit 0; fi
[ -n "$unit" ] || exit 0
setting() {
  value=
  template=$unit
  case "$unit" in *@*.service) template="${unit%%@*}@.service" ;; esac
  fragment="$loaded/transient/$unit"
  [ -f "$fragment" ] || fragment="$loaded/config/$unit"
  [ -f "$fragment" ] || fragment="$loaded/config/$template"
  for file in "$fragment" "$loaded/config/$unit.d"/*.conf; do
    [ -f "$file" ] || continue
    while IFS= read -r line || [ -n "$line" ]; do
      case "$line" in "$1="*) value=${line#*=} ;; esac
    done < "$file"
  done
  echo "$value"
}
uptime() {
  read -r up _ < /proc/uptime
  echo "${up%.*}${up#*.}"
}
boot() {
  command=$(setting ExecStart)
  eval "set -- ${command#:}"
  program=$1
  shift
  case "$program" in %h*) program=$HOME${program#??} ;; esac
  [ -x "$program" ] || exit 1
  /usr/bin/rm -f "${HOME:?}/up-${unit:?}"
  # Its own session: a daemon booted while a query runs is not part of that query.
  UNIT=$unit /usr/bin/setsid "$program" "$@" </dev/null >/dev/null 2>&1 &
  # A daemon that is not recorded could never be stopped.
  echo $! > "$units/$unit.pid" || { kill $!; exit 1; }
  tries=0
  while [ ! -e "$HOME/up-$unit" ] && [ $tries -lt 500 ]; do /usr/bin/sleep 0.01; tries=$((tries + 1)); done
}
halt() {
  if alive "$unit"; then
    kill "$number"
    tries=0
    while alive "$unit" && [ $tries -lt 500 ]; do /usr/bin/sleep 0.01; tries=$((tries + 1)); done
  fi
  if [ "$(setting KillMode)" != process ] && [ -f "$units/$unit.cgroup" ]; then
    while read -r member; do kill "$member"; done < "$units/$unit.cgroup"
  fi
  /usr/bin/rm -f "$units/$unit.pid"
}
link="$config/default.target.wants/$unit"
case "$verb" in
  show)
    # `hang-show`: the manager never answers.
    [ -e "$HOME/hang-show" ] && hang
    [ -e "$HOME/fail-show-$unit" ] && exit 1
    # `starting`: a start job is queued. It ends after two queries.
    if [ -e "$HOME/starting" ]; then
      echo . >> "$HOME/starting"
      if [ "$(/usr/bin/wc -l < "$HOME/starting")" -gt 2 ]; then
        /usr/bin/rm "${HOME:?}/starting"
        boot
      fi
    fi
    # `fail-query`: the manager does not answer about the installed unit.
    [ -e "$HOME/fail-query" ] && [ ! -f "$transient/$unit" ] && exit 1
    # `stopping`: a stop job is under way. It ends after two queries, as the definitions then read.
    if [ -e "$HOME/stopping" ]; then
      echo . >> "$HOME/stopping"
      if [ "$(/usr/bin/wc -l < "$HOME/stopping")" -gt 2 ]; then
        /usr/bin/rm "${HOME:?}/stopping"
        halt
        /usr/bin/rm -f "${transient:?}/${unit:?}" "${loaded:?}/transient/${unit:?}"
      fi
    fi
    if [ ! -f "$transient/$unit" ]; then
      case "$*" in *--property=MainPID)
        # `hang-pid`: asking for the installed unit's main process never answers.
        [ -e "$HOME/hang-pid" ] && hang
        # `late-ready`: no process shows until a query made 80 s or more after the start is
        # held to its end, so only a later reading sees it. Ages are centiseconds of the clock
        # host sync waits by.
        if [ -s "$HOME/late-ready" ] && [ ! -e "$HOME/held" ]; then
          read -r began < "$HOME/late-ready"
          if [ $(( $(uptime) - began )) -ge 8000 ]; then : > "$HOME/held"; hang; fi
          echo MainPID=0; exit 0
        fi ;;
      esac
    fi
    if [ -f "$transient/$unit" ]; then
      echo Transient=yes; echo "FragmentPath=$transient/$unit"
    else
      echo Transient=no; echo "FragmentPath=$config/$unit"
    fi
    echo DropInPaths=
    # `vanished`: the installed unit's process ends as soon as it has been asked for.
    if [ -e "$HOME/vanished" ] && [ ! -f "$transient/$unit" ]; then echo MainPID=4194304
    elif alive "$unit"; then echo "MainPID=$number"; else echo MainPID=0; fi
    if [ -e "$HOME/stopping" ]; then echo ActiveState=deactivating; echo Job=7
    elif [ -e "$HOME/starting" ]; then
      # `restart-ends`: the queued job is a restart, shown while its stop half runs.
      if [ -e "$HOME/restart-ends" ]; then echo ActiveState=deactivating
      else echo ActiveState=activating; fi
      echo Job=8
    elif [ -e "$HOME/hung" ]; then echo ActiveState=activating; echo Job=9
    elif alive "$unit"; then echo ActiveState=active; echo Job=
    else echo ActiveState=inactive; echo Job=; fi ;;
  list-jobs)
    # `job-ends`: the queued job ends between the two queries.
    if [ -e "$HOME/job-ends" ] && [ -e "$HOME/stopping" ]; then
      /usr/bin/rm "${HOME:?}/stopping"
      halt
      /usr/bin/rm -f "${transient:?}/${unit:?}" "${loaded:?}/transient/${unit:?}"
    elif [ -e "$HOME/job-ends" ] && [ -e "$HOME/starting" ]; then
      /usr/bin/rm "${HOME:?}/starting"
      boot
    elif [ -e "$HOME/stopping" ]; then echo "7 $unit stop waiting"
    elif [ -e "$HOME/starting" ]; then echo "8 $unit start waiting"
    elif [ -e "$HOME/hung" ]; then echo "9 $unit start waiting"; fi ;;
  stop)
    if [ -e "$HOME/fail-stop" ]; then /usr/bin/rm "${HOME:?}/fail-stop"; exit 1; fi
    # The run is killed while its stop job is still under way.
    if [ -e "$HOME/kill-during-stop" ]; then
      /usr/bin/rm "${HOME:?}/kill-during-stop"; : > "$HOME/stopping"; kill -9 $PPID; exit 1
    fi
    /usr/bin/rm -f "${HOME:?}/hung"
    halt
    /usr/bin/rm -f "${transient:?}/${unit:?}" "${loaded:?}/transient/${unit:?}" ;;
  restart)
    halt; boot
    if [ -f "$HOME/after-restart-$unit" ]; then
      read -r other < "$HOME/after-restart-$unit"
      : > "$HOME/busy-$other"
      tries=0
      while [ ! -s "$HOME/work-$other" ] && [ $tries -lt 500 ]; do /usr/bin/sleep 0.01; tries=$((tries + 1)); done
    fi ;;
  start)
    alive "$unit" && exit 0
    # The manager answers again once the way back starts the previous daemon.
    if [ -f "$transient/$unit" ] && [ -e "$HOME/hang-show" ]; then /usr/bin/rm "${HOME:?}/hang-show"; fi
    if [ ! -f "$transient/$unit" ]; then
      if [ -e "$HOME/kill-at-start" ]; then /usr/bin/rm "$HOME/kill-at-start"; kill -9 $PPID; exit 1; fi
      [ -e "$HOME/fail-start" ] && exit 1
      # `order-hangs`: the manager takes the start order and never returns.
      [ -e "$HOME/order-hangs" ] && hang
      # `start-hangs`: the start job never ends; only a start that waits for it hangs.
      if [ -e "$HOME/start-hangs" ]; then
        case "$*" in *--no-block*) : > "$HOME/hung"; exit 0 ;; esac
        hang
      fi
      if [ -e "$HOME/kill-while-starting" ]; then
        /usr/bin/rm "${HOME:?}/kill-while-starting"; : > "$HOME/starting"; kill -9 $PPID; exit 1
      fi
    fi
    boot
    if [ ! -f "$transient/$unit" ] && [ -e "$HOME/late-ready" ]; then
      uptime > "$HOME/late-ready"
    fi
    if [ ! -f "$transient/$unit" ] && [ -e "$HOME/kill-after-start" ]; then
      /usr/bin/rm "${HOME:?}/kill-after-start"; kill -9 $PPID
    fi ;;
  enable)
    case "$path" in
      /*) ;;
      *) [ -f "$transient/$unit" ] && exit 1; path="$config/$unit" ;;
    esac
    /usr/bin/mkdir -p "$config/default.target.wants"
    /usr/bin/ln -sfn "$path" "$link" ;;
  disable) /usr/bin/rm -f "$link" ;;
  is-enabled)
    [ -e "$HOME/fail-enabled" ] && exit 1
    if [ -f "$transient/$unit" ]; then echo transient; exit 1
    elif [ -e "$units/$unit.runtime" ]; then echo enabled-runtime
    elif [ -L "$link" ]; then echo enabled
    elif [ -L "${XDG_RUNTIME_DIR:-$HOME/runtime}/systemd/user/default.target.wants/$unit" ]; then
      echo enabled-runtime
    else echo disabled; exit 1; fi ;;
  is-active) if alive "$unit"; then echo active; else echo inactive; exit 3; fi ;;
esac
exit 0
"#;
