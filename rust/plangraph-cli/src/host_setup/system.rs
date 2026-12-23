//! The system steps: low priority, packages, the daily trim and lingering.
use super::host::look;
use super::{Applied, Ctx, Entry, State};

pub(super) const PRIORITY: Entry = Entry {
    id: "priority",
    root: true,
    needs: &[],
    undo: "remove the umask line of both profiles and the slice drop-in, then daemon-reload",
    check: priority_check,
    apply: priority_apply,
};
pub(super) const PACKAGES: Entry = Entry {
    id: "packages",
    root: true,
    needs: &[],
    undo: "by hand: apt-get remove the names in the log",
    check: packages_check,
    apply: packages_apply,
};
pub(super) const TRIM: Entry = Entry {
    id: "trim",
    root: true,
    needs: &[],
    undo: "remove both fstrim drop-ins, then daemon-reload",
    check: trim_check,
    apply: trim_apply,
};
pub(super) const LINGER: Entry = Entry {
    id: "linger",
    root: true,
    needs: &[],
    undo: "loginctl disable-linger",
    check: linger_check,
    apply: linger_apply,
};

const PACKAGE_NAMES: [&str; 11] = [
    "gh",
    "jq",
    "ripgrep",
    "bubblewrap",
    "python3",
    "python3-dev",
    "python3-venv",
    "unzip",
    "xz-utils",
    "openssh-client",
    "ufw",
];
const PROFILES: [&str; 2] = [".profile", ".bashrc"];
const UMASK: &str = "umask 022";
/// A public one-line source for a profile that is missing or empty.
const UMASK_FILE: &str = "/etc/plangraph/host-setup.umask";
const SYSTEMD: &str = "/etc/systemd/system";

fn has(ctx: &mut Ctx, unit: &str, wanted: &[String], properties: &[&str]) -> Result<bool, String> {
    let mut argv = vec!["systemctl", "show", unit];
    for property in properties {
        argv.extend(["-p", property]);
    }
    let shown = ctx.answer(&argv)?.ok_or("systemctl show failed")?;
    Ok(wanted
        .iter()
        .all(|want| shown.lines().any(|line| line == want)))
}

/// A root-owned file's text; `None` only when it is absent.
fn text_of(ctx: &Ctx, logical: &str) -> Result<Option<String>, String> {
    match look(&ctx.path(logical), logical)? {
        None => Ok(None),
        Some(_) => std::fs::read_to_string(ctx.path(logical))
            .map(Some)
            .map_err(|e| format!("{logical}: {}", e.kind())),
    }
}

/// What a drop-in held of the settings this installer writes, for the log line that lets an
/// undo restore them. No other line is copied: the path says where it was.
fn previous(ctx: &Ctx, logical: &str, own: &[&str]) -> Result<String, String> {
    Ok(match text_of(ctx, logical)? {
        None => format!("{logical} was absent"),
        Some(old) => {
            let held: Vec<String> = old
                .lines()
                .filter_map(|line| line.split_once('='))
                .filter(|(name, _)| own.contains(&name.trim()))
                .map(|(name, value)| format!("{}={}", name.trim(), value.trim()))
                .collect();
            format!("{logical} held [{}]", held.join(" "))
        }
    })
}

fn profile_done(ctx: &mut Ctx, file: &str) -> Result<bool, String> {
    let output = ctx.user_capture(&["head", "-n", "1", "--", file])?;
    let first = String::from_utf8_lossy(&output.stdout);
    Ok(output.status.success() && first.split('\n').next() == Some(UMASK))
}

fn drop_in(ctx: &Ctx) -> Result<(String, String, Option<u64>), String> {
    let slice = format!("user-{}.slice", ctx.user()?.uid);
    let high = ctx.values.memory_gb.filter(|_| !ctx.wsl);
    let mut text = "[Slice]\nCPUWeight=20\nIOWeight=20\n".to_string();
    if let Some(gb) = high {
        text.push_str(&format!("MemoryHigh={gb}G\n"));
    }
    Ok((slice, text, high))
}

fn priority_check(ctx: &mut Ctx) -> Result<State, String> {
    let home = ctx.user()?.home;
    for name in PROFILES {
        if !profile_done(ctx, &format!("{home}/{name}"))? {
            return Ok(State::Missing);
        }
    }
    let (slice, text, high) = drop_in(ctx)?;
    let have = text_of(ctx, &format!("{SYSTEMD}/{slice}.d/50-plangraph.conf"))?;
    if have.as_ref() != Some(&text) {
        return Ok(State::Missing);
    }
    let mut wanted: Vec<String> = ["CPUWeight=20", "IOWeight=20", "NeedDaemonReload=no"]
        .map(String::from)
        .to_vec();
    if let Some(gb) = high {
        wanted.push(format!("MemoryHigh={}", gb << 30));
    }
    let loaded = has(
        ctx,
        &slice,
        &wanted,
        &["CPUWeight", "IOWeight", "MemoryHigh", "NeedDaemonReload"],
    )?;
    Ok(if loaded { State::Done } else { State::Missing })
}

/// Root never writes below the fleet user's home: every profile change runs as that user.
fn priority_apply(ctx: &mut Ctx) -> Result<Applied, String> {
    let home = ctx.user()?.home;
    let mut lacking = Vec::new();
    for name in PROFILES {
        if !profile_done(ctx, &format!("{home}/{name}"))? {
            lacking.push(name);
        }
    }
    let (slice, text, _) = drop_in(ctx)?;
    let path = format!("{SYSTEMD}/{slice}.d/50-plangraph.conf");
    let before = previous(ctx, &path, &["CPUWeight", "IOWeight", "MemoryHigh"])?;
    ctx.undo(
        "priority",
        &format!("no umask line first in [{}]; {before}", lacking.join(" ")),
    )?;
    for name in &lacking {
        let file = format!("{home}/{name}");
        // Both profiles can be one file, which then has its line already.
        if profile_done(ctx, &file)? {
            continue;
        }
        let resolved = ctx.user_capture(&["readlink", "-f", "--", &file])?;
        let target = String::from_utf8_lossy(&resolved.stdout).trim().to_string();
        if !resolved.status.success() || target.is_empty() {
            return Err(format!("cannot resolve {name}"));
        }
        let empty = look(&ctx.path(&target), &target)?.is_none_or(|found| found.len() == 0);
        if empty {
            ctx.publish(UMASK_FILE, &format!("{UMASK}\n"))?;
            ctx.user_change(&["cp", UMASK_FILE, &target])?;
        } else {
            ctx.user_change(&["sed", "-i", &format!("1i {UMASK}"), &target])?;
        }
    }
    ctx.publish(&path, &text)?;
    ctx.change(&["systemctl", "daemon-reload"], &[])?;
    Ok(Applied::Changed("umask line and slice weights set".into()))
}

fn missing_packages(ctx: &mut Ctx) -> Result<Vec<&'static str>, String> {
    let mut missing = Vec::new();
    for name in PACKAGE_NAMES {
        let output = ctx.capture(&["dpkg-query", "-W", "-f=${db:Status-Status}", name])?;
        let installed = match output.status.code() {
            Some(0) => String::from_utf8_lossy(&output.stdout).trim() == "installed",
            Some(1) => false,
            _ => return Err(format!("dpkg-query {name} failed")),
        };
        if !installed {
            missing.push(name);
        }
    }
    Ok(missing)
}

fn packages_check(ctx: &mut Ctx) -> Result<State, String> {
    Ok(if missing_packages(ctx)?.is_empty() {
        State::Done
    } else {
        State::Missing
    })
}

fn packages_apply(ctx: &mut Ctx) -> Result<Applied, String> {
    let missing = missing_packages(ctx)?;
    ctx.undo("packages", &format!("not installed: {}", missing.join(" ")))?;
    let env = [("DEBIAN_FRONTEND", "noninteractive")];
    let apt = ["apt-get", "-o", "DPkg::Lock::Timeout=300"];
    ctx.change(&[&apt[..], &["update"]].concat(), &env)?;
    ctx.change(&[&apt[..], &["install", "-y"], &missing].concat(), &env)?;
    Ok(Applied::Changed(format!("installed {}", missing.join(" "))))
}

/// Ubuntu's `fstrim` units skip themselves in WSL (`ConditionVirtualization`).
fn trim_files() -> [(&'static str, String); 2] {
    let clear = "[Unit]\nConditionVirtualization=\n";
    [
        (
            "fstrim.timer",
            format!("{clear}[Timer]\nOnCalendar=\nOnCalendar=daily\n"),
        ),
        ("fstrim.service", clear.to_string()),
    ]
}

fn trim_path(unit: &str) -> String {
    format!("{SYSTEMD}/{unit}.d/50-plangraph-wsl.conf")
}

fn trim_check(ctx: &mut Ctx) -> Result<State, String> {
    if !ctx.wsl {
        return Ok(State::Skip("not WSL".into()));
    }
    for (unit, text) in trim_files() {
        let loaded = ["NeedDaemonReload=no".to_string()];
        let have = text_of(ctx, &trim_path(unit))?;
        if have.as_ref() != Some(&text) || !has(ctx, unit, &loaded, &["NeedDaemonReload"])? {
            return Ok(State::Missing);
        }
    }
    // Another drop-in can win over ours, so the loaded schedule is what counts.
    let shown = ctx
        .answer(&["systemctl", "show", "fstrim.timer", "-p", "TimersCalendar"])?
        .ok_or("systemctl show failed")?;
    let calendars: Vec<&str> = shown
        .lines()
        .filter(|line| line.starts_with("TimersCalendar="))
        .collect();
    if !matches!(calendars[..], [one] if one.contains("OnCalendar=*-*-* 00:00:00 ;")) {
        return Ok(State::Missing);
    }
    for (question, wanted) in [("is-enabled", "enabled"), ("is-active", "active")] {
        if timer_state(ctx, question)? != wanted {
            return Ok(State::Missing);
        }
    }
    Ok(State::Done)
}

/// The word `systemctl` answers with; no word is no answer, never "not so".
fn timer_state(ctx: &mut Ctx, question: &str) -> Result<String, String> {
    let output = ctx.capture(&["systemctl", question, "fstrim.timer"])?;
    let word = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if word.is_empty() {
        return Err(format!("systemctl {question} fstrim.timer gave no answer"));
    }
    Ok(word)
}

fn trim_apply(ctx: &mut Ctx) -> Result<Applied, String> {
    let mut before = Vec::new();
    for (unit, text) in trim_files() {
        let own: Vec<&str> = text
            .lines()
            .filter_map(|line| Some(line.split_once('=')?.0))
            .collect();
        before.push(previous(ctx, &trim_path(unit), &own)?);
    }
    for (question, yes) in [("is-enabled", "enabled"), ("is-active", "active")] {
        let not = if timer_state(ctx, question)? == yes {
            ""
        } else {
            "not "
        };
        before.push(format!("timer was {not}{yes}"));
    }
    ctx.undo("trim", &before.join("; "))?;
    for (unit, text) in trim_files() {
        ctx.publish(&trim_path(unit), &text)?;
    }
    ctx.change(&["systemctl", "daemon-reload"], &[])?;
    ctx.change(&["systemctl", "enable", "fstrim.timer"], &[])?;
    ctx.change(&["systemctl", "restart", "fstrim.timer"], &[])?;
    Ok(Applied::Changed("daily trim drop-ins written".into()))
}

fn linger_check(ctx: &mut Ctx) -> Result<State, String> {
    let user = ctx.user()?.name;
    let answer = ctx.answer(&["loginctl", "show-user", &user, "-p", "Linger"])?;
    Ok(if answer.as_deref() == Some("Linger=yes") {
        State::Done
    } else {
        State::Missing
    })
}

fn linger_apply(ctx: &mut Ctx) -> Result<Applied, String> {
    let user = ctx.user()?.name;
    ctx.undo("linger", "lingering was off")?;
    ctx.change(&["loginctl", "enable-linger", &user], &[])?;
    Ok(Applied::Changed("lingering was off".into()))
}
