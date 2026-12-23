//! The system steps (low priority, packages, the daily trim, lingering) and `fstab` access.
use super::{Applied, Ctx, Entry, State};
use crate::atomic;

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

fn file_is(ctx: &Ctx, logical: &str, text: &str) -> bool {
    std::fs::read_to_string(ctx.path(logical)).is_ok_and(|have| have == text)
}

fn profile_done(ctx: &mut Ctx, file: &str) -> Result<bool, String> {
    let output = ctx.user_capture(&["head", "-n", "1", "--", file])?;
    Ok(output.status.success() && String::from_utf8_lossy(&output.stdout).trim_end() == UMASK)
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
    if !file_is(
        ctx,
        &format!("{SYSTEMD}/{slice}.d/50-plangraph.conf"),
        &text,
    ) {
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
    let mut changed = Vec::new();
    for name in PROFILES {
        let file = format!("{home}/{name}");
        if profile_done(ctx, &file)? {
            continue;
        }
        let resolved = ctx.user_capture(&["readlink", "-f", "--", &file])?;
        let target = String::from_utf8_lossy(&resolved.stdout).trim().to_string();
        if !resolved.status.success() || target.is_empty() {
            return Err(format!("cannot resolve {name}"));
        }
        if ctx.user_capture(&["test", "-s", &target])?.status.success() {
            ctx.user_change(&["sed", "-i", &format!("1i {UMASK}"), &target])?;
        } else {
            ctx.publish(UMASK_FILE, &format!("{UMASK}\n"), 0o644)?;
            ctx.user_change(&["cp", UMASK_FILE, &target])?;
        }
        changed.push(name);
    }
    let (slice, text, _) = drop_in(ctx)?;
    let path = format!("{SYSTEMD}/{slice}.d/50-plangraph.conf");
    // The previous keys go to the log, so the undo can restore them.
    let before = std::fs::read_to_string(ctx.path(&path)).map_or("was absent".into(), |old| {
        let keys = old
            .lines()
            .filter(|l| l.starts_with("CPU") || l.starts_with("IO") || l.starts_with("Memory"));
        format!("was [{}]", keys.collect::<Vec<_>>().join(" "))
    });
    ctx.publish(&path, &text, 0o644)?;
    ctx.change(&["systemctl", "daemon-reload"], &[])?;
    Ok(Applied::Changed(format!(
        "umask line added to [{}]; slice drop-in {before}",
        changed.join(" ")
    )))
}

fn missing_packages(ctx: &mut Ctx) -> Result<Vec<&'static str>, String> {
    let mut missing = Vec::new();
    for name in PACKAGE_NAMES {
        let status = ctx.answer(&["dpkg-query", "-W", "-f=${db:Status-Status}", name])?;
        if status.as_deref() != Some("installed") {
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
        if !file_is(ctx, &trim_path(unit), &text)
            || !has(ctx, unit, &loaded, &["NeedDaemonReload"])?
        {
            return Ok(State::Missing);
        }
    }
    for (question, wanted) in [("is-enabled", "enabled"), ("is-active", "active")] {
        let answer = ctx.answer(&["systemctl", question, "fstrim.timer"])?;
        if answer.as_deref() != Some(wanted) {
            return Ok(State::Missing);
        }
    }
    Ok(State::Done)
}

fn trim_apply(ctx: &mut Ctx) -> Result<Applied, String> {
    for (unit, text) in trim_files() {
        ctx.publish(&trim_path(unit), &text, 0o644)?;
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
    ctx.change(&["loginctl", "enable-linger", &user], &[])?;
    Ok(Applied::Changed("lingering was off".into()))
}

/// One `fstab` row: what is mounted and where.
pub(super) struct Row {
    pub source: String,
    pub target: String,
}

pub(super) fn table(ctx: &Ctx) -> Result<String, String> {
    match std::fs::read_to_string(ctx.path("/etc/fstab")) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("/etc/fstab: {}", e.kind())),
    }
}

pub(super) fn rows(ctx: &Ctx) -> Result<Vec<Row>, String> {
    Ok(table(ctx)?
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let source = fields.next()?.to_string();
            let target = fields.next()?.trim_end_matches('/').to_string();
            Some(Row { source, target })
        })
        .collect())
}

/// The fstab row of the work root; two rows leave the mounted one open.
pub(super) fn row(ctx: &Ctx) -> Result<Option<String>, String> {
    let mut found: Vec<Row> = rows(ctx)?;
    found.retain(|r| r.target == ctx.values.work_root());
    if found.len() > 1 {
        return Err("two fstab rows name the work root".into());
    }
    Ok(found.pop().map(|r| r.source))
}

/// Append one ext4 row, keeping a backup of the table.
pub(super) fn add_row(ctx: &mut Ctx, source: &str, options: &str) -> Result<(), String> {
    let path = ctx.path("/etc/fstab");
    let mut text = table(ctx)?;
    if !text.is_empty() {
        atomic::backup(&path, text.as_bytes()).map_err(|e| format!("back up fstab: {e}"))?;
        if !text.ends_with('\n') {
            text.push('\n');
        }
    }
    text.push_str(&format!(
        "{source} {} ext4 {options} 0 2\n",
        ctx.values.work_root()
    ));
    ctx.publish("/etc/fstab", &text, 0o644)
}
