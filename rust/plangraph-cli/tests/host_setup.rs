#![cfg(unix)]
//! `plangraph host-setup` over a fake host: no test touches the real one.
mod host_setup_support;

use host_setup_support::*;
use plangraph_cli::host_setup::{self, Applied, Ctx, Entry, State};
use std::os::unix::fs::PermissionsExt;

#[test]
fn apply_is_check_first_and_repeatable() {
    let mut fake = Fake::new();
    fake.installed.insert("jq".into());
    fake.write("/users/fleet/.profile", "export A=1\n");
    fake.write("/users/fleet/.config/plangraph/plangraph.env", "PG_URL=u\n");
    std::fs::create_dir_all(fake.path("/etc/plangraph")).unwrap();
    let closed = std::fs::Permissions::from_mode(0o700);
    std::fs::set_permissions(fake.path("/etc/plangraph"), closed).unwrap();

    let before = fake.snapshot();
    let (code, plan) = fake.run("plan", &[]);
    assert_eq!(code, 0, "{plan}");
    for step in ["priority", "packages", "workdisk", "trim", "linger"] {
        assert!(plan.contains(step), "{plan}");
    }
    assert!(plan.contains("undo: "), "{plan}");
    assert_eq!(fake.run("check", &[]).0, 1);
    assert!(fake.changes.is_empty());
    assert_eq!(fake.snapshot(), before);

    let (code, out) = fake.run("apply", &["--work-root", WORK]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        fake.read("/users/fleet/.profile"),
        "umask 022\nexport A=1\n"
    );
    assert_eq!(fake.read("/users/fleet/.bashrc"), "umask 022\n");
    let install = fake.changes.iter().find(|c| c.contains("install")).unwrap();
    assert!(
        install.contains("ripgrep") && !install.contains(" jq"),
        "{install}"
    );
    assert!(fake.linger);
    assert_eq!(fake.read(LOG).lines().count(), 5);
    assert_eq!((mode(&fake, SAVED), mode(&fake, LOG)), (0o644, 0o644));
    assert_eq!(mode(&fake, "/etc/plangraph"), 0o701);
    let as_user = fake.raw.iter().find(|c| c.contains("sed -i")).unwrap();
    assert!(as_user.starts_with("runuser -u fleet -- env "), "{as_user}");
    assert!(as_user.contains("PG_URL=u "), "{as_user}");
    let runtime = as_user
        .split(' ')
        .find_map(|a| a.strip_prefix("XDG_RUNTIME_DIR="));
    assert_eq!(runtime, Some("/run/user/1000"), "{as_user}");
    let path = as_user.split(' ').find_map(|a| a.strip_prefix("PATH="));
    let mut entries = path.unwrap().split(':');
    for folder in [".local", ".cargo", ".opencode"] {
        let wanted = format!("/users/fleet/{folder}/bin");
        assert_eq!(entries.next(), Some(wanted.as_str()), "{as_user}");
    }

    let changed = fake.changes.len();
    let (code, out) = fake.run("apply", &[]);
    assert_eq!((code, fake.changes.len()), (0, changed), "{out}");
    assert_eq!(fake.read(LOG).lines().count(), 10);
    let second = fake.read(LOG);
    assert!(second.lines().skip(5).all(|l| !l.contains(" changed ")));
    let (code, out) = fake.run("check", &["--json"]);
    assert_eq!(code, 0, "{out}");
    let report: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(report["steps"][0]["state"], "done");
}

#[test]
fn answers_are_saved_and_later_runs_keep_them() {
    let mut fake = Fake::new();
    let sheet = "keeper_url = \"http://k:1\"\ncontroller_public_key = \"ssh-ed25519 AAAA c\"\n\
        commit_name = \"Fleet\"\ncommit_email = \"f@example.org\"\ndata_repo = \"o/data\"\n";
    fake.write("/site.toml", sheet);
    let only = ["--only", "linger"];
    let first = ["--site", "/site.toml", "--shared", "--trusted-admins"];
    let (code, out) = fake.run("apply", &[&only[..], &first[..], &["--firewall"]].concat());
    assert_eq!(code, 0, "{out}");
    assert_eq!(fake.run("apply", &only).0, 0);
    let saved = fake.read(SAVED);
    for line in [
        "host = \"h1\"",
        "work_root = \"/mnt/plangraph-work\"",
        "shared = true",
        "trusted_admins = true",
        "firewall = true",
        "data_repo = \"o/data\"",
    ] {
        assert!(saved.contains(line), "{saved}");
    }
    assert_eq!(fake.run("apply", &["--only", "linger", "--shared"]).0, 0);
    assert!(fake.read(SAVED).contains("trusted_admins = false"));

    let args: Vec<String> = ["plan", "--host", "other"].map(String::from).to_vec();
    let mut out = Vec::new();
    assert_eq!(host_setup::run(&args, &mut fake, &mut out), 2);
    fake.write("/site.toml", &format!("{sheet}token = \"x\"\n"));
    assert_eq!(fake.run("plan", &["--site", "/site.toml"]).0, 2);

    let mut shared = Fake::new();
    shared.sudo_group = "sudo:x:27:owner,other".into();
    assert_eq!(shared.run("apply", &only).0, 0);
    assert!(shared.read(SAVED).contains("shared = true"));
}

#[test]
fn a_second_apply_is_refused_while_one_runs() {
    let mut fake = Fake::new();
    std::fs::create_dir_all(fake.path("/etc/plangraph")).unwrap();
    let held = plangraph_cli::atomic::lock(&fake.path(SAVED)).unwrap();
    let (code, out) = fake.run("apply", &["--only", "linger"]);
    assert_eq!(code, 2, "{out}");
    assert!(fake.changes.is_empty() && !fake.path(SAVED).exists());
    drop(held);
    assert_eq!(fake.run("apply", &["--only", "linger"]).0, 0);
}

fn probe(ctx: &mut Ctx, name: &str) -> Result<State, String> {
    let path = ctx.host.root().join(name);
    Ok(if path.exists() {
        State::Done
    } else {
        State::Missing
    })
}

fn make(ctx: &mut Ctx, name: &str) -> Result<Applied, String> {
    std::fs::write(ctx.host.root().join(name), "").map_err(|e| e.to_string())?;
    Ok(Applied::Changed("made".into()))
}

const TABLE: [Entry; 3] = [
    Entry {
        id: "base",
        root: true,
        needs: &[],
        undo: "rm base",
        check: |c| probe(c, "base"),
        apply: |c| make(c, "base"),
    },
    Entry {
        id: "upper",
        root: true,
        needs: &["base"],
        undo: "rm upper",
        check: |c| probe(c, "upper"),
        apply: |c| make(c, "upper"),
    },
    Entry {
        id: "free",
        root: true,
        needs: &[],
        undo: "rm free",
        check: |c| probe(c, "free"),
        apply: |c| make(c, "free"),
    },
];

fn table(fake: &mut Fake, only: &str) -> (i32, String) {
    let args: Vec<String> = [
        "apply", "--host", "h1", "--user", "fleet", "--yes", "--only", only,
    ]
    .map(String::from)
    .to_vec();
    let mut out = Vec::new();
    let code = host_setup::run_table(&TABLE, &args, fake, &mut out);
    (code, String::from_utf8(out).unwrap())
}

#[test]
fn failed_step_and_unmet_need_stop_only_what_depends() {
    let mut fake = Fake::new();
    let (code, out) = table(&mut fake, "upper,free");
    assert_eq!(code, 3, "{out}");
    assert!(!fake.path("/base").exists() && !fake.path("/upper").exists());
    assert!(fake.path("/free").exists());
    let log = fake.read(LOG);
    assert!(
        log.contains(" upper wait base") && log.contains(" free changed made"),
        "{log}"
    );
    assert_eq!(table(&mut fake, "base").0, 0);
    assert_eq!(table(&mut fake, "upper").0, 0);
    assert!(fake.path("/upper").exists());

    let mut fake = Fake::new();
    fake.fail.push("apt-get".into());
    let (code, out) = fake.run("apply", &[]);
    assert_eq!(code, 2, "{out}");
    let log = fake.read(LOG);
    let steps: Vec<_> = log.lines().map(|l| l.split(' ').nth(1).unwrap()).collect();
    assert_eq!(steps, ["priority", "packages"], "{log}");
    assert!(log.contains(" packages fail apt-get exited 1"), "{log}");

    fake.uid = 1000;
    let changes = fake.changes.len();
    assert_eq!(fake.run("apply", &[]).0, 2);
    assert_eq!(fake.changes.len(), changes);
    assert_eq!(fake.read(LOG), log);
}

#[test]
fn priority_and_limits_come_first() {
    let mut fake = Fake::new();
    assert_eq!(fake.run("apply", &["--memory-gb", "8"]).0, 0);
    assert_eq!(
        fake.read(DROP_IN),
        "[Slice]\nCPUWeight=20\nIOWeight=20\nMemoryHigh=8G\n"
    );
    let first: Vec<_> = fake.changes.iter().take(3).map(|c| c.as_str()).collect();
    assert!(first[0].starts_with("cp ") && first[0].ends_with("/.profile"));
    assert!(first[1].starts_with("cp ") && first[1].ends_with("/.bashrc"));
    assert_eq!(first[2], "systemctl daemon-reload");

    let mut wsl = Fake::new().wsl();
    assert_eq!(wsl.run("apply", &["--memory-gb", "8"]).0, 0);
    assert_eq!(wsl.read(DROP_IN), "[Slice]\nCPUWeight=20\nIOWeight=20\n");

    let mut cut = Fake::new();
    cut.fail.push("daemon-reload".into());
    assert_eq!(cut.run("apply", &["--only", "priority"]).0, 2);
    assert!(!cut.read(DROP_IN).is_empty());
    cut.fail.clear();
    let old = "[Slice]\nCPUWeight=80\n";
    cut.write(DROP_IN, old);
    assert_eq!(cut.run("check", &["--only", "priority"]).0, 1);
    assert_eq!(cut.run("apply", &["--only", "priority"]).0, 0);
    assert_eq!(cut.run("check", &["--only", "priority"]).0, 0);
    let log = cut.read(LOG);
    assert!(log.contains("slice drop-in was [CPUWeight=80]"), "{log}");
}

#[test]
fn disk_format_needs_typed_yes_and_survives_interruption() {
    // The installer's own image needs no question, and an interrupted one is redone.
    let mut fake = Fake::new();
    fake.fail.push("mkfs".into());
    assert_eq!(disk(&mut fake, "apply", &[]).0, 2);
    assert!(!fake.path(IMAGE).exists());
    fake.fail.clear();
    fake.write(&format!("{IMAGE}.new"), "half");
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 0, "{out}");
    assert!(!fake.path(&format!("{IMAGE}.new")).exists());
    assert_eq!(mode(&fake, IMAGE), 0o600);
    let size = std::fs::metadata(fake.path(IMAGE)).unwrap().len();
    assert_eq!(size, (400 - 100 - 1) << 30);
    let row = format!("{IMAGE} {WORK} ext4 loop,nofail 0 2\n");
    assert_eq!(fake.read("/etc/fstab"), format!("# table\n{row}"));
    assert_eq!(fake.owners[&format!("{WORK}/plangraph/sccache")], 1000);

    let mut small = Fake::new();
    assert_eq!(disk(&mut small, "apply", &["--image-gb", "39"]).0, 2);
    assert_eq!(small.count("mkfs"), 0);

    // A file that is not this installer's image is never written.
    for (stat, kind) in [
        ("regular file:1000:600", "ext4"),
        ("regular file:0:600", "xfs"),
    ] {
        let mut foreign = Fake::new();
        foreign.write(IMAGE, "data");
        (foreign.image_stat, foreign.image_type) = (stat.into(), kind.into());
        assert_eq!(disk(&mut foreign, "apply", &[]).0, 2);
        assert_eq!(foreign.count("mkfs") + foreign.count("mount /"), 0);
        assert_eq!(foreign.read(IMAGE), "data");
    }
}

#[test]
fn every_wsl_host_trims_daily() {
    let trim = ["--only", "trim"];
    let mut native = Fake::new();
    let (code, out) = native.run("apply", &trim);
    assert_eq!(code, 0, "{out}");
    assert!(native.changes.is_empty() && native.read(LOG).contains(" trim skip "));

    let mut fake = Fake::new().wsl();
    assert_eq!(fake.run("check", &trim).0, 1);
    assert_eq!(fake.run("apply", &trim).0, 0);
    let folder = "/etc/systemd/system";
    let timer = fake.read(&format!("{folder}/fstrim.timer.d/50-plangraph-wsl.conf"));
    let service = fake.read(&format!("{folder}/fstrim.service.d/50-plangraph-wsl.conf"));
    assert_eq!(
        timer,
        "[Unit]\nConditionVirtualization=\n[Timer]\nOnCalendar=\nOnCalendar=daily\n"
    );
    assert_eq!(service, "[Unit]\nConditionVirtualization=\n");
    assert!(fake
        .changes
        .iter()
        .any(|c| c == "systemctl enable fstrim.timer"));
    assert_eq!(fake.run("check", &trim).0, 0);
    fake.loaded.clear();
    assert_eq!(fake.run("check", &trim).0, 1);
}
