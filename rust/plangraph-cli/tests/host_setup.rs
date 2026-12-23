#![cfg(unix)]
//! `plangraph host-setup` over a fake host: no test touches the real one.
mod host_setup_support;

use host_setup_support::*;
use plangraph_cli::host_setup::{self, Applied, Ctx, Entry, State};
use std::os::unix::fs::{MetadataExt, PermissionsExt};

#[test]
fn apply_is_check_first_and_repeatable() {
    let mut fake = Fake::new();
    fake.installed.insert("jq".into());
    fake.write("/users/fleet/.profile", "export A=1\n");
    let env = "PG_URL=http://k:1\nHTTP_PROXY=http://me:pw@proxy:3128\n";
    fake.write("/users/fleet/.config/plangraph/plangraph.env", env);
    std::fs::create_dir_all(fake.path("/etc/plangraph")).unwrap();
    fake.change_mode("700", "/etc/plangraph");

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

    // Folders get their final mode whatever the caller's umask says.
    // SAFETY: umask only sets the process file creation mask.
    unsafe { libc::umask(0o077) };
    let (code, out) = fake.run("apply", &["--work-root", WORK]);
    assert_eq!(code, 0, "{out}");
    let slice = "/etc/systemd/system/user-1000.slice.d";
    for folder in [WORK, slice, "/var/log/plangraph"] {
        assert_eq!(mode(&fake, folder), 0o755, "{folder}");
    }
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
    assert_eq!(fake.results().len(), 5);
    let log = fake.read(LOG);
    for undo in ["priority", "packages", "workdisk", "linger"] {
        assert!(log.contains(&format!(" {undo} undo ")), "{log}");
    }
    assert_eq!((mode(&fake, SAVED), mode(&fake, LOG)), (0o644, 0o644));
    assert_eq!(mode(&fake, "/etc/plangraph"), 0o701);
    assert!(
        fake.changes[0].starts_with("chmod o+x "),
        "{:?}",
        fake.changes
    );

    // Only the fixed names reach a command line.
    let as_user = fake.raw.iter().find(|c| c.contains("sed -i")).unwrap();
    assert!(as_user.starts_with("runuser -u fleet -- env "), "{as_user}");
    let names: Vec<&str> = as_user
        .split(' ')
        .filter_map(|word| word.split_once('=').map(|(name, _)| name))
        .collect();
    assert_eq!(names, ["HOME", "PATH", "PG_URL", "XDG_RUNTIME_DIR"]);
    assert!(fake.raw.iter().all(|c| !c.contains("me:pw")));
    let path = as_user.split(' ').find_map(|a| a.strip_prefix("PATH="));
    let mut entries = path.unwrap().split(':');
    for folder in [".local", ".cargo", ".opencode"] {
        let wanted = format!("/users/fleet/{folder}/bin");
        assert_eq!(entries.next(), Some(wanted.as_str()), "{as_user}");
    }

    let changed = fake.changes.len();
    let saved = std::fs::metadata(fake.path(SAVED)).unwrap().ino();
    let (code, out) = fake.run("apply", &[]);
    assert_eq!((code, fake.changes.len()), (0, changed), "{out}");
    assert_eq!(std::fs::metadata(fake.path(SAVED)).unwrap().ino(), saved);
    assert_eq!(fake.results().len(), 10);
    let second = fake.results();
    assert!(second.iter().skip(5).all(|l| !l.contains(" changed ")));
    let (code, out) = fake.run("check", &["--json"]);
    assert_eq!(code, 0, "{out}");
    let report: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(report["steps"][0]["state"], "done");

    fake.write(
        "/users/fleet/.config/plangraph/plangraph.env",
        "PG_URL=http://me:pw@k:1\n",
    );
    let (code, out) = fake.run("check", &["--only", "priority"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("PG_URL") && !out.contains("me:pw"), "{out}");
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
        "shared = true",
        "trusted_admins = true",
        "firewall = true",
        "data_repo = \"o/data\"",
    ] {
        assert!(saved.contains(line), "{saved}");
    }
    assert!(!saved.contains("work_root"), "{saved}");
    assert_eq!(fake.run("apply", &["--only", "linger", "--shared"]).0, 0);
    assert!(fake.read(SAVED).contains("trusted_admins = false"));

    let args: Vec<String> = ["plan", "--host", "other"].map(String::from).to_vec();
    let mut out = Vec::new();
    assert_eq!(host_setup::run(&args, &mut fake, &mut out), 2);
    for bad in [
        format!("{sheet}token = \"x\"\n"),
        sheet.replace("k:1", "k:port"),
        sheet.replace("k:1", "k:70000"),
    ] {
        fake.write("/site.toml", &bad);
        assert_eq!(fake.run("plan", &["--site", "/site.toml"]).0, 2, "{bad}");
    }
    for (url, code) in [("https://h:x/r", 2), ("https://h:443/r", 0)] {
        assert_eq!(fake.run("plan", &["--repo", url]).0, code, "{url}");
    }

    // A second administrator counts by the primary group too.
    let mut shared = Fake::new();
    shared
        .accounts
        .push("other:x:1001:27::/users/other:/bin/bash".into());
    assert_eq!(shared.run("apply", &only).0, 0);
    assert!(shared.read(SAVED).contains("shared = true"));
}

#[test]
fn only_an_absent_file_counts_as_absent() {
    let mut fake = Fake::new();
    std::fs::create_dir_all(fake.path(SAVED)).unwrap();
    for verb in ["plan", "check", "apply"] {
        let (code, out) = fake.run(verb, &["--only", "linger"]);
        assert_eq!(code, 2, "{verb} {out}");
        assert!(out.contains("host-setup.toml"), "{out}");
    }
    assert!(fake.changes.is_empty());

    // A hand-built host must name its work root; a path that cannot be looked at refuses.
    let env = "/users/fleet/.config/plangraph/plangraph.env";
    let mut fake = Fake::new();
    fake.write(env, "PG_URL=u\n");
    assert_eq!(disk(&mut fake, "apply", &[]).0, 2);
    assert!(fake.changes.is_empty() && !fake.path(SAVED).exists());
    assert_eq!(disk(&mut fake, "apply", &["--work-root", WORK]).0, 0);

    let mut fake = Fake::new();
    fake.write("/users/fleet/.config", "not a folder");
    let (code, out) = disk(&mut fake, "apply", &[]);
    assert_eq!(code, 2, "{out}");
    assert!(
        out.contains("plangraph.env") && fake.changes.is_empty(),
        "{out}"
    );
}

#[test]
fn a_report_that_cannot_be_written_is_an_error() {
    struct Full;
    impl std::io::Write for Full {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::StorageFull.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut fake = Fake::new();
    for json in [&[][..], &["--json"]] {
        let mut args = ["plan", "--host", "h1", "--user", "fleet"].to_vec();
        args.extend(json);
        let args: Vec<String> = args.into_iter().map(String::from).collect();
        assert_eq!(host_setup::run(&args, &mut fake, &mut Full), 2);
    }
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
    let log = fake.results();
    let steps: Vec<_> = log.iter().map(|l| l.split(' ').nth(1).unwrap()).collect();
    assert_eq!(steps, ["priority", "packages"], "{log:?}");
    assert!(
        log[1].contains(" packages fail apt-get exited 1"),
        "{log:?}"
    );

    fake.uid = 1000;
    let changes = fake.changes.len();
    let written = fake.read(LOG);
    assert_eq!(fake.run("apply", &[]).0, 2);
    assert_eq!(fake.changes.len(), changes);
    assert_eq!(fake.read(LOG), written);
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

    // The file is right and only the loaded weights are wrong.
    let only = ["--only", "priority"];
    let mut cut = Fake::new();
    cut.write(DROP_IN, "[Slice]\nCPUWeight=80\n");
    cut.fail.push("daemon-reload".into());
    assert_eq!(cut.run("apply", &only).0, 2);
    let log = cut.read(LOG);
    assert!(log.contains("slice drop-in was [CPUWeight=80]"), "{log}");
    cut.fail.clear();
    assert_eq!(cut.run("apply", &only).0, 0);
    assert_eq!(cut.run("check", &only).0, 0);
    cut.cpu_weight = Some("80".into());
    assert_eq!(cut.read(DROP_IN), "[Slice]\nCPUWeight=20\nIOWeight=20\n");
    assert_eq!(cut.run("check", &only).0, 1);
}

#[test]
fn disk_image_is_made_once_and_survives_interruption() {
    let mut fake = Fake::new();
    let table = fake.path("/etc/fstab");
    std::fs::set_permissions(&table, std::fs::Permissions::from_mode(0o600)).unwrap();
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
    assert_eq!(mode(&fake, "/etc/fstab"), 0o600);
    assert_eq!(fake.owners[&format!("{WORK}/plangraph/sccache")], FLEET);
    assert_eq!(fake.count("chown"), 0);
    let changes = fake.changes.len();
    assert_eq!(disk(&mut fake, "apply", &[]).0, 0);
    assert_eq!(fake.changes.len(), changes);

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
        foreign.write(&format!("{IMAGE}.uuid"), "1111-aaaa\n");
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
    let clear = "[Unit]\nConditionVirtualization=\n";
    let timer = format!("{clear}[Timer]\nOnCalendar=\nOnCalendar=daily\n");
    assert_eq!(fake.read(TIMER), timer);
    assert_eq!(fake.read(SERVICE), clear);
    assert!(fake.read(LOG).contains(" trim undo "));
    assert_eq!(fake.run("check", &trim).0, 0);

    // Enabled, active and the loaded schedule are three separate facts.
    fake.timer_enabled = false;
    assert_eq!(fake.run("check", &trim).0, 1);
    fake.timer_enabled = true;
    fake.timer_active = false;
    assert_eq!(fake.run("check", &trim).0, 1);
    fake.timer_active = true;
    fake.calendar = Some("Mon *-*-* 00:00:00".into());
    assert_eq!(fake.run("check", &trim).0, 1);
    fake.calendar = None;
    fake.loaded.clear();
    assert_eq!(fake.run("check", &trim).0, 1);
}
