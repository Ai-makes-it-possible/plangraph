//! `plangraph lane-cleanup` when something is in doubt: unreadable evidence, a refused push, a
//! missing or broken second door. Each keeps the branch.
#![cfg(unix)]

mod lane_support;
use lane_support::{git, Fixture};
use pg_worker_core::executable_test_support::write_script;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn has(f: &Fixture, name: &str) -> bool {
    f.branches().iter().any(|branch| branch == name)
}

/// Branches inside main, old enough that no age rule keeps them.
fn finished(names: &[&str]) -> Fixture {
    let f = Fixture::new();
    for (i, name) in names.iter().enumerate() {
        f.aged(name, "main", &format!("f{i}.txt"));
    }
    f.merge_into_main(names);
    f
}

#[test]
fn a_log_setting_cannot_make_a_young_commit_look_old() {
    let f = finished(&["old"]);
    f.lane("signed", "main", "s.txt", "s\n");
    let gpg = f.root.path().join("gpg-dir");
    fs::create_dir_all(&gpg).unwrap();
    write_script(
        &gpg,
        "gpg",
        "#!/bin/sh\ncase \" $* \" in\n  *' --verify '*) echo 'fixture signature note' >&2 ;;\n  *) cat >/dev/null; printf '\\n[GNUPG:] SIG_CREATED \\n' >&2; printf '%s\\n' '-----BEGIN PGP SIGNATURE-----' x '-----END PGP SIGNATURE-----' ;;\nesac\n",
    );
    let program = gpg.join("gpg");
    git(
        &f.work,
        &["config", "gpg.program", program.to_str().unwrap()],
    );
    git(&f.work, &["config", "user.signingkey", "fixture"]);
    git(&f.work, &["commit", "--amend", "--no-edit", "-q", "-S"]);
    git(
        &f.work,
        &["push", "-q", "-f", "origin", "signed:refs/heads/signed"],
    );
    f.merge_into_main(&["signed"]);
    git(&f.work, &["config", "log.showSignature", "true"]);
    let shown = git(&f.work, &["log", "-1", "--format=%ct", "signed"]);
    assert!(
        shown.parse::<u64>().is_err(),
        "the fixture must bite: {shown}"
    );
    f.hook_on(true);
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 0, "{text}");
    assert!(has(&f, "signed") && !has(&f, "old"), "{text}");
    assert!(text.contains("younger than 72 hours"), "{text}");
}

#[test]
fn a_lane_whose_only_proof_is_its_merged_pull_request_goes() {
    let f = Fixture::new();
    let squashed = f.lane("lane/squashed", "main", "s.txt", "s\n");
    let older = f.lane("lane/reworked", "main", "r.txt", "r\n");
    f.lane("lane/reworked", "lane/reworked", "r2.txt", "r2\n");
    f.set_history("lane/squashed", &[(1, "MERGED", "main", &squashed, false)]);
    f.set_history("lane/reworked", &[(2, "MERGED", "main", &older, false)]);
    f.hook_on(true);
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 0, "{text}");
    assert!(
        !has(&f, "lane/squashed") && has(&f, "lane/reworked"),
        "{text}"
    );
    assert!(text.contains("pr-merged deleted"), "{text}");
}

#[test]
fn open_pull_requests_have_no_ceiling() {
    let f = finished(&["free", "used"]);
    let mut rows: Vec<String> = (0..1200)
        .map(|i| {
            format!(r#"{{"number":{i},"headRefName":"other/{i}","baseRefName":"main","headRefOid":"x"}}"#)
        })
        .collect();
    rows.push(
        r#"{"number":5000,"headRefName":"used","baseRefName":"main","headRefOid":"x"}"#.into(),
    );
    f.set("pulls.json", &format!("[{}]", rows.join(",")));
    f.hook_on(true);
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 0, "{text}");
    assert!(has(&f, "used") && !has(&f, "free"), "{text}");
}

#[test]
fn an_incomplete_open_pull_request_read_stops_the_run() {
    let f = finished(&["a", "b"]);
    f.hook_on(true);
    f.set("pulls.json", "gateway timeout");
    for extra in [&[][..], &["--apply"][..]] {
        let (code, text) = f.cleanup(extra);
        assert_eq!(code, 2, "{text}");
        assert!(text.contains("could not be read whole"), "{text}");
    }
    assert!(has(&f, "a") && has(&f, "b"));
    // The read right before the push of the first branch fails: the second is not tried.
    f.set("pulls.json", "[]");
    f.set("head-a.json", "gateway timeout");
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("could not be read whole"), "{text}");
    assert!(has(&f, "a") && has(&f, "b"), "{text}");
}

#[test]
fn a_refused_branch_goes_behind_the_untried_ones() {
    let f = finished(&["a", "b"]);
    let bare = f.work.parent().unwrap().join("fixture/origin.git");
    write_script(
        &bare.join("hooks"),
        "update",
        "#!/bin/sh\n[ \"$1\" != refs/heads/a ]\n",
    );
    f.site_config("[lane_cleanup]\nmax_deletes = 1\n");
    f.hook_on(true);
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 3, "{text}");
    assert!(has(&f, "a") && has(&f, "b"), "{text}");
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 0, "{text}");
    assert!(has(&f, "a") && !has(&f, "b"), "{text}");
}

#[test]
fn the_program_checks_the_remote_mark_without_any_hook() {
    let f = finished(&["a"]);
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 3, "{text}");
    assert!(
        text.contains("is not marked plangraph-lane-delete=app"),
        "{text}"
    );
    assert!(has(&f, "a"));
    git(
        &f.work,
        &["config", "remote.origin.plangraph-lane-delete", "app"],
    );
    let (code, text) = f.cleanup(&["--apply"]);
    assert_eq!(code, 0, "{text}");
    assert!(!has(&f, "a"), "{text}");
}

#[test]
fn a_relative_site_config_names_the_same_file_for_the_hook() {
    let f = finished(&["a"]);
    for (dir, config) in [
        (f.root.path(), ""),
        (
            f.work.as_path(),
            "[lane_cleanup]\nprotected_branches = [\"a\"]\n",
        ),
    ] {
        fs::create_dir_all(dir.join("rel")).unwrap();
        fs::write(dir.join("rel/site.toml"), config).unwrap();
    }
    f.hook_on(true);
    let out = f
        .cleanup_command(&["--apply"])
        .current_dir(f.root.path())
        .env("PLANGRAPH_SITE_CONFIG", "rel/site.toml")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(!has(&f, "a"), "{out:?}");
}

/// The repository's hook alone, fed one delete record, with `gate` as the `plangraph` on PATH.
fn hook(f: &Fixture, gate: Option<&str>) -> (bool, String) {
    let bin = f.root.path().join("gate-bin");
    let _ = fs::remove_dir_all(&bin);
    fs::create_dir_all(&bin).unwrap();
    if let Some(script) = gate {
        write_script(&bin, "plangraph", &format!("#!/bin/sh\n{script}\n"));
    }
    let record = f.root.path().join("record.tsv");
    fs::write(&record, "").unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/hooks/pre-push");
    let mut child = Command::new("python3")
        .arg(script)
        .args(["origin", "url"])
        .current_dir(&f.work)
        .env_clear()
        .env("HOME", f.root.path())
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("PLANGRAPH_STATE_DIR", f.root.path().join("hook-state"))
        .env("PLANGRAPH_LANE_DELETE_RECORD", &record)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let line = format!(
        "(delete) {} refs/heads/x {}\n",
        "0".repeat(40),
        "1".repeat(40)
    );
    child
        .stdin
        .take()
        .unwrap()
        .write_all(line.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn the_hook_allows_only_a_successful_literal_true() {
    let f = Fixture::new();
    let (allowed, text) = hook(&f, Some("echo true"));
    assert!(allowed, "{text}");
    for gate in [
        "echo true; exit 1",
        "echo true; kill -9 $$",
        "exit 2",
        "echo",
    ] {
        let (allowed, text) = hook(&f, Some(gate));
        assert!(!allowed, "{gate}: {text}");
    }
    for gate in [Some("echo false"), None] {
        let (allowed, text) = hook(&f, gate);
        assert!(!allowed, "{gate:?}: {text}");
        assert_eq!(
            text, "pre-push: refused delete of refs/heads/x\n",
            "{gate:?}"
        );
    }
}
