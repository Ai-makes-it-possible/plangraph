//! The one start of a resumed session: a tmux session of its own, the program in a scope of
//! its own, so it ends with neither the daemon nor another session.

use crate::uv_guard;
use std::{io, path::Path};

/// Runs one command: exit code, stdout, stderr.
pub(in crate::session::restart) trait Shell {
    fn run(&self, argv: &[String]) -> io::Result<(i32, String, String)>;
}

const VARIADIC: [&str; 3] = ["--mcp-config", "--disallowed-tools", "--allowed-tools"];
const VALUED: [&str; 5] = [
    "--permission-mode",
    "--settings",
    "--append-system-prompt",
    "--effort",
    "--model",
];
const SCOPE: [&str; 5] = ["systemd-run", "--user", "--scope", "--quiet", "--collect"];
/// Lines of a program that ended at once that the alert carries.
const TAIL_LINES: usize = 6;

/// The arguments a resumed session keeps of the ones it ran with: its MCP and tool
/// settings (the first value of a list), then permissions, settings, model and effort.
pub(super) fn flags(args: &[String]) -> Vec<String> {
    let pick = |wanted: &[&str]| {
        let mut kept = Vec::new();
        for (at, arg) in args.iter().enumerate() {
            let flag = arg.split_once('=').map_or(arg.as_str(), |(f, _)| f);
            if !wanted.contains(&flag) {
                continue;
            }
            if arg.contains('=') {
                kept.push(arg.clone());
            } else if let Some(value) = args.get(at + 1) {
                kept.extend([arg.clone(), value.clone()]);
            }
        }
        kept
    };
    let mut kept = pick(&VARIADIC);
    if args.iter().any(|a| a == "--strict-mcp-config") {
        kept.push("--strict-mcp-config".to_owned());
    }
    kept.extend(pick(&VALUED));
    kept
}

/// What the resumed session is told.
pub(super) fn prompt(name: &str, when: &str) -> String {
    format!(
        "Automatic restart of {name}: this session ended on its own at about {when} (memory, \
         crash or restart of the background service) and was resumed with its whole \
         conversation. Go on now without waiting: 1. if you had already handed over and no \
         successor of your role is live, launch the successor; 2. otherwise start your timers, \
         watches and background programs again, they ended with you; 3. check your writers on \
         the worker computers and restart what died; 4. write one line about it into the state \
         file of your role."
    )
}

/// What one start needs.
pub(super) struct Start<'a> {
    pub program: &'a str,
    pub name: &'a str,
    pub cwd: &'a str,
    pub sid: &'a str,
    pub args: &'a [String],
    pub prompt: String,
}

/// tmux reads a trailing `;` of an argument as the end of its command.
fn escaped(arg: String) -> String {
    match arg.strip_suffix(';') {
        Some(head) => format!("{head}\\;"),
        None => arg,
    }
}

/// The command of a start and the exact target of the tmux session it opens.
fn command(start: &Start<'_>) -> Result<(Vec<String>, String), String> {
    let session: String = start
        .name
        .chars()
        .map(|c| if matches!(c, '.' | ':') { '-' } else { c })
        .collect();
    let target = format!("={session}:");
    let words = |list: &[&str]| list.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
    let mut argv = words(&SCOPE);
    argv.extend(words(&["tmux", "new-session", "-d", "-s"]));
    argv.extend([session, "-c".to_owned(), start.cwd.to_owned()]);
    // A checkout on a Windows drive gets the same Linux project environment as a new launch.
    let home = std::env::home_dir().unwrap_or_default();
    if let Some(env) = uv_guard::project_environment(Path::new(start.cwd), &home)? {
        let value = format!("{}={}", uv_guard::PROJECT_ENV, env.display());
        argv.extend(["-e".to_owned(), value]);
    }
    let mut inner = words(&SCOPE);
    inner.extend(words(&["--", start.program, "--resume", start.sid]));
    inner.extend(flags(start.args));
    inner.extend(words(&[
        "--remote-control",
        start.name,
        "-n",
        start.name,
        &start.prompt,
    ]));
    argv.extend(inner.into_iter().map(escaped));
    // Kept when the program ends at once, so that its words can be read.
    argv.extend(words(&[";", "set-option", "-w", "-t", &target]));
    argv.extend(words(&["remain-on-exit", "on"]));
    Ok((argv, target))
}

/// Start the session and look whether it stays. Err: the words of what failed.
pub(super) fn start(shell: &dyn Shell, wait: &dyn Fn(), start: &Start<'_>) -> Result<(), String> {
    let (argv, target) = command(start)?;
    let run = |argv: &[String]| shell.run(argv).map_err(|e| format!("not run: {e}"));
    let tmux = |args: &[&str]| {
        let mut argv = vec!["tmux".to_owned()];
        argv.extend(args.iter().map(|a| (*a).to_owned()));
        run(&argv)
    };
    let (code, _, stderr) = run(&argv)?;
    if code != 0 {
        return Err(format!("exit {code}: {}", stderr.trim()));
    }
    wait();
    let (code, dead, stderr) = tmux(&["display-message", "-p", "-t", &target, "#{pane_dead}"])?;
    if code != 0 {
        return Err(format!(
            "no tmux session after the start: {}",
            stderr.trim()
        ));
    }
    // A tmux command that was run and refused is a fault like one that was not run.
    let done = |args: &[&str]| match tmux(args)? {
        (0, out, _) => Ok(out),
        (code, _, stderr) => Err(format!("exit {code}: {}", stderr.trim())),
    };
    if dead.trim() == "0" {
        return done(&["set-option", "-w", "-t", &target, "remain-on-exit", "off"])
            .map(drop)
            .map_err(|why| format!("it runs, but its tmux session keeps remain-on-exit: {why}"));
    }
    let tail = match done(&["capture-pane", "-p", "-t", &target, "-S", "-50"]) {
        Ok(pane) => {
            let lines: Vec<&str> = pane.lines().filter(|l| !l.trim().is_empty()).collect();
            lines[lines.len().saturating_sub(TAIL_LINES)..].join(" | ")
        }
        Err(why) => format!("its output is unreadable: {why}"),
    };
    // The dead session goes in every case: its name would refuse the next start.
    match done(&["kill-session", "-t", &target]) {
        Ok(_) => Err(format!("ended at once: {tail}")),
        Err(why) => Err(format!(
            "ended at once: {tail}; the dead tmux session {target} is left: {why}"
        )),
    }
}
