//! The real command line copying a verified dump to two fake hosts over fake `ssh` and `scp`.

#[path = "support/fleet.rs"]
mod fleet;

use fleet::{dumps, files, seed, text, Fleet, UNIT};
use pg_keeper_backup::{copy, names};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

const COPIES: [&str; 2] = ["compact", "workstation"];

/// A run with what the systemd unit passes.
fn run(fleet: &Fleet, env: &[(&str, &str)]) -> Output {
    fleet.run_with(&UNIT, env)
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// The `ssh`, `scp` and `docker` calls the fakes logged.
fn calls(fleet: &Fleet) -> String {
    fs::read_to_string(fleet.tmp.path().join("calls.log")).unwrap()
}

/// One dump name per day for `days` days, all long past.
fn old_dumps(days: u64) -> Vec<String> {
    (0..days)
        .map(|day| names::dump_name(19200, 1_700_000_000 + day * 86_400))
        .collect()
}

#[test]
fn a_verified_dump_appears_on_both_hosts_with_the_same_bytes() {
    let fleet = Fleet::new();
    let out = run(&fleet, &[]);
    assert!(out.status.success(), "{}", text(&out));
    let [name] = dumps(&fleet.local).try_into().unwrap();
    let want = fs::read(fleet.local.join(&name)).unwrap();
    for host in COPIES {
        assert_eq!(
            files(&fleet.host(host)),
            std::slice::from_ref(&name),
            "{host}"
        );
        assert_eq!(fs::read(fleet.host(host).join(&name)).unwrap(), want);
        assert_eq!(mode(&fleet.host(host).join(&name)), 0o600);
        assert_eq!(mode(&fleet.host(host)), 0o700);
    }
    // the backup's own host takes no copy
    assert!(!fleet.host("code").exists());
    assert_eq!(mode(&fleet.local), 0o700);
    let line = fleet.ledger().lines().last().unwrap().to_owned();
    assert!(
        line.contains("copied=compact,workstation failed=- ") && line.ends_with(&name),
        "{line}"
    );
    // every checksum is read back before the plain name exists
    let calls = calls(&fleet);
    for host in COPIES {
        let of_host: Vec<_> = calls
            .lines()
            .filter(|l| l.starts_with(&format!("ssh {host} ")))
            .collect();
        let read = of_host.iter().position(|l| l.contains("sha256sum"));
        let renamed = of_host.iter().position(|l| l.contains("mv -f"));
        assert!(read.is_some() && read < renamed, "{of_host:?}");
    }
}

#[test]
fn only_a_verified_dump_of_a_run_that_asks_for_copies_reaches_another_host() {
    for args in [&["dump", "--verify"][..], &["dump", "--copy"][..]] {
        let fleet = Fleet::new();
        let out = fleet.run_with(args, &[]);
        assert!(out.status.success(), "{}", text(&out));
        let calls = calls(&fleet);
        assert!(
            !calls
                .lines()
                .any(|l| l.starts_with("ssh ") || l.starts_with("scp ")),
            "{args:?}: {calls}"
        );
        assert!(COPIES.iter().all(|host| !fleet.host(host).exists()));
        assert_eq!(fleet.ledger().lines().count(), 1, "{args:?}");
    }
}

#[test]
fn a_host_that_is_away_is_named_and_the_other_gets_its_copy() {
    let fleet = Fleet::new();
    let out = run(&fleet, &[("FAKE_SSH_AWAY", "compact")]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("compact: "), "{}", text(&out));
    assert!(dumps(&fleet.host("compact")).is_empty());
    assert_eq!(dumps(&fleet.host("workstation")), dumps(&fleet.local));
    let ledger = fleet.ledger();
    assert!(
        ledger.contains("copied=workstation failed=compact "),
        "{ledger}"
    );
}

#[test]
fn a_broken_copy_never_gets_a_dump_name_and_removes_nothing_there() {
    let fleet = Fleet::new();
    let old = old_dumps(40);
    seed(
        &fleet.host("compact"),
        old.iter().map(String::as_str),
        "old",
    );
    let out = run(&fleet, &[("FAKE_SCP_BROKEN", "compact")]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("checksum"), "{}", text(&out));
    assert_eq!(files(&fleet.host("compact")), old);
    assert_eq!(dumps(&fleet.host("workstation")).len(), 1);
    assert!(fleet.ledger().contains("failed=compact "));
}

#[test]
fn retention_on_a_host_counts_regular_files_only_and_leaves_other_names() {
    let fleet = Fleet::new();
    let host = fleet.host("compact");
    let old = old_dumps(120);
    // the last is one name whose second line looks like a newer dump
    let broken = format!(
        "junk\n{}",
        names::dump_name(19200, 1_700_000_000 + 150 * 86_400)
    );
    let others = ["notes.txt", "by-hand.dump", ".keeper-old.part", &broken];
    seed(&host, old.iter().map(String::as_str).chain(others), "old");
    // newer than every file, and neither is a dump
    let folder = names::dump_name(19200, 1_700_000_000 + 130 * 86_400);
    let link = names::dump_name(19200, 1_700_000_000 + 140 * 86_400);
    fs::create_dir(host.join(&folder)).unwrap();
    std::os::unix::fs::symlink(host.join("notes.txt"), host.join(&link)).unwrap();
    let out = run(&fleet, &[]);
    assert!(out.status.success(), "{}", text(&out));
    for name in others.into_iter().chain([folder.as_str(), link.as_str()]) {
        assert!(host.join(name).exists(), "{name}");
    }
    let [new] = dumps(&fleet.local).try_into().unwrap();
    let kept: Vec<String> = dumps(&host)
        .into_iter()
        .filter(|name| *name != folder && *name != link)
        .collect();
    assert!(kept.contains(&new), "{kept:?}");
    // 14 days that lie in 4 weeks, then the newest dump of 4 weeks more
    assert_eq!(kept.len(), 18, "{kept:?}");
    assert!(!host.join(&old[0]).exists());
}

#[test]
fn two_transfers_of_one_dump_at_once_both_end_whole() {
    let fleet = Fleet::new();
    // a recorded dump without copies, and the same in a second backup folder
    assert!(fleet.run_with(&["dump", "--verify"], &[]).status.success());
    let made = dumps(&fleet.local);
    let second = fleet.host("second");
    for name in files(&fleet.local) {
        let text = fs::read_to_string(fleet.local.join(&name)).unwrap();
        seed(&second, [&*name], &text);
    }
    let meeting = fleet.host("meeting");
    fs::create_dir(&meeting).unwrap();
    // neither run can make a dump of its own, so only that dump travels
    let env = [
        ("FAKE_DOCKER_FULL", "1"),
        ("FAKE_SCP_MEET", meeting.to_str().unwrap()),
    ];
    let outs = std::thread::scope(|s| {
        let other = s.spawn(|| fleet.run_in(&second, &UNIT, &env));
        [run(&fleet, &env), other.join().unwrap()]
    });
    for (dir, out) in [&fleet.local, &second].into_iter().zip(outs) {
        let line = fs::read_to_string(dir.join("keeper-schema-ledger.txt")).unwrap();
        assert!(
            line.contains("copied=compact,workstation failed=- "),
            "{}",
            text(&out)
        );
    }
    for host in COPIES {
        assert_eq!(files(&fleet.host(host)), made);
        assert_eq!(
            fs::read(fleet.host(host).join(&made[0])).unwrap(),
            fs::read(fleet.local.join(&made[0])).unwrap()
        );
    }
}

/// Set the file back past the day after which a temporary file is a leftover.
fn age(path: &Path) {
    let file = fs::File::options().write(true).open(path).unwrap();
    let two_days_ago = SystemTime::now() - Duration::from_secs(2 * 86_400);
    file.set_modified(two_days_ago).unwrap();
}

/// A run to a host that has no room for a new temporary file while an old one is there.
fn run_to_a_full_host(writable: bool) {
    let fleet = Fleet::new();
    let host = fleet.host("compact");
    let dump = names::dump_name(19200, 1_700_000_000);
    let old = format!(".{dump}.a1B2c3D4e5.part");
    seed(&host, [&*old], "left");
    age(&host.join(&old));
    if !writable {
        let mut folder = fs::metadata(&host).unwrap().permissions();
        folder.set_readonly(true);
        fs::set_permissions(&host, folder).unwrap();
    }
    let out = run(&fleet, &[("FAKE_SSH_NO_ROOM", host.to_str().unwrap())]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(files(&host), dumps(&fleet.local), "{}", text(&out));
}

#[test]
fn a_full_host_is_freed_of_old_temporary_files_before_a_new_one_is_made() {
    run_to_a_full_host(true);
}

#[test]
fn the_folder_mode_is_set_before_old_temporary_files_are_removed() {
    // its owner can remove nothing until the run sets the mode
    run_to_a_full_host(false);
}

#[test]
fn an_answer_that_is_not_the_temporary_name_ends_that_copy() {
    let fleet = Fleet::new();
    let out = run(&fleet, &[("FAKE_SSH_NOISE", "compact")]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("compact: mktemp"), "{}", text(&out));
    let calls = calls(&fleet);
    let touched = |call: &&str| {
        call.starts_with("scp compact ")
            || call.starts_with("ssh compact ")
                && ["mv -f", "rm -f", "chmod 600"]
                    .iter()
                    .any(|c| call.contains(c))
    };
    assert_eq!(calls.lines().find(touched), None, "{calls}");
    let ledger = fleet.ledger();
    assert!(
        ledger.contains("copied=workstation failed=compact "),
        "{ledger}"
    );
}

#[test]
fn old_temporary_files_of_an_interrupted_copy_go_before_the_next_one() {
    let fleet = Fleet::new();
    let host = fleet.host("compact");
    let dump = names::dump_name(19200, 1_700_000_000);
    let stale = format!(".{dump}.1.part");
    let fresh = format!(".{dump}.2.part");
    let released = format!(".{dump}.part");
    let random = format!(".{dump}.a1B2c3D4e5.part");
    // old as well, and each only looks like a temporary file of a copy; the program never
    // writes a process id with a sign or a zero in front, and the last one is a single name
    // whose second line is that of the fresh file
    let others = [
        ".other.part".to_owned(),
        format!(".{dump}.old.part"),
        format!(".{dump}.+3.part"),
        format!(".{dump}.007.part"),
        ".keeper-schema-seq1-by-hand.dump.1.part".to_owned(),
        ".keeper-schema-seqX.dump.notes.part".to_owned(),
        format!(".keeper-schema-seq\n{fresh}"),
    ];
    let all = [&stale, &released, &random, &fresh]
        .into_iter()
        .chain(&others);
    seed(&host, all.map(String::as_str), "left");
    for name in others.iter().chain([&stale, &released, &random]) {
        age(&host.join(name));
    }
    // the transfer fails: what is left shows what the run removed before it
    let out = run(&fleet, &[("FAKE_SCP_BROKEN", "compact")]);
    assert!(out.status.success(), "{}", text(&out));
    let mut kept: Vec<String> = others.into_iter().chain([fresh]).collect();
    kept.sort();
    assert_eq!(files(&host), kept);
}

#[test]
fn a_pruning_error_stops_no_copy_and_no_pruning_on_the_hosts() {
    let mut fleet = Fleet::new();
    let old = old_dumps(120);
    seed(
        &fleet.host("compact"),
        old.iter().map(String::as_str),
        "old",
    );
    // The backup folder's path is so long that the new dump and the ledger still fit below
    // PATH_MAX, but old names padded like these do not: nobody can remove them, root included.
    let long: Vec<String> = old
        .iter()
        .map(|name| name.replace("seq19200", &format!("seq{:0>200}", 19200)))
        .collect();
    let short = fleet.local.clone();
    seed(&short, long.iter().map(String::as_str), "old");
    let mut deep = fleet.tmp.path().to_path_buf();
    while deep.as_os_str().len() < 3_700 {
        deep.push("d".repeat(200));
    }
    deep.push("d".repeat(3_950 - 1 - deep.as_os_str().len()));
    fs::create_dir_all(deep.parent().unwrap()).unwrap();
    fs::rename(&short, &deep).unwrap();
    fleet.local = deep;
    let out = run(&fleet, &[]);
    fs::rename(&fleet.local, &short).unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("pruning "), "{}", text(&out));
    for host in COPIES {
        assert!(!dumps(&fleet.host(host)).is_empty(), "{host}");
    }
    assert!(!fleet.host("compact").join(&old[0]).exists());
    assert!(short.join(&long[0]).exists());
}

#[test]
fn a_copy_line_that_cannot_be_written_ends_the_command_with_an_error() {
    let fleet = Fleet::new();
    let out = run(&fleet, &[("FAKE_SCP_THEN", "block-ledger")]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("ledger:"), "{}", text(&out));
}

#[test]
fn only_a_host_with_a_dump_folder_is_a_copy_host_and_a_bad_folder_is_named() {
    let fleet = Fleet::new();
    let dir = fleet.host("workstation").display().to_string();
    fleet.registry(&[
        ("code", "{}".to_owned()),
        ("compact", "{}".to_owned()),
        ("relative", r#"{"PG_KEEPER_BACKUP_DIR":"dumps"}"#.to_owned()),
        (
            "workstation",
            format!(r#"{{"PG_KEEPER_BACKUP_DIR":"{dir}"}}"#),
        ),
    ]);
    let out = run(&fleet, &[]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!calls(&fleet).contains("ssh compact"));
    let ledger = fleet.ledger();
    assert!(
        ledger.contains("copied=workstation failed=relative "),
        "{ledger}"
    );
}

#[test]
fn a_registry_that_cannot_be_read_is_recorded_and_the_dump_stands() {
    let fleet = Fleet::new();
    fs::remove_file(fleet.tmp.path().join("hosts.json")).unwrap();
    let out = run(&fleet, &[]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("hosts registry"), "{}", text(&out));
    assert!(fleet.ledger().contains("copied=- failed=* "));
    assert_eq!(dumps(&fleet.local).len(), 1);
}

#[test]
fn the_listing_tells_a_missing_folder_from_one_that_cannot_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    let list_after = |before: &str, dir: &Path| {
        let command = copy::list_command(dir.to_str().unwrap());
        let out = Command::new("sh")
            .args(["-c", &format!("{before}{command}")])
            .output()
            .unwrap();
        copy::listed(out.status.code(), &String::from_utf8_lossy(&out.stdout))
    };
    let list = |dir: &Path| list_after("", dir);
    let dir = tmp.path().join("dumps");
    assert_eq!(list(&dir), Some(Vec::new()));
    assert_eq!(list(&dir.join("deeper")), Some(Vec::new()));
    seed(&dir, ["a.dump"], "x");
    fs::create_dir(dir.join("b.dump")).unwrap();
    std::os::unix::fs::symlink(dir.join("a.dump"), dir.join("c.dump")).unwrap();
    assert_eq!(list(&dir), Some(vec!["a.dump".to_owned()]));
    // a file where the folder or its parent should be, and a listing that fails: each holds
    // for root too, whom no mode keeps out
    assert_eq!(list(&dir.join("a.dump")), None);
    assert_eq!(list(&dir.join("a.dump").join("dumps")), None);
    assert_eq!(list_after("find() { return 1; }; ", &dir), None);
}
