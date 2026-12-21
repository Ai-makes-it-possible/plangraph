use super::*;

pub(super) const HEAD: &str = "e4349e064cddfff602de2faa35210964061dee03";
pub(super) const MERGE: &str = "2b6e677d927e33a0ad7217ea73e216fa9d09f46e";
pub(super) const PREVIOUS: &str = "12300331d1b52f27eb96895a15eb1177c289b2bd";
pub(super) const LOG: &str = "# Decisions log\n\n| id | project | decision |\n|---|---|---|\n| D-7170 | plangraph | old row |\n";
pub(super) const CHANGES: &str = "# CHANGELOG (frozen)\n- D-7170: old line\n";

/// Run Git against one of the fixture repositories.
pub(super) fn sh_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

pub(super) struct Fixture {
    _dir: tempfile::TempDir,
    pub(super) train: PathBuf,
    pub(super) data: PathBuf,
    pub(super) origin: PathBuf,
}

/// Configure finish for the fixture PR and its two repositories.
pub(super) fn args(fx: &Fixture, apply: bool) -> Finish {
    Finish {
        pr: 1347,
        previous_main: PREVIOUS.into(),
        repo: fx.train.clone(),
        data_repo: fx.data.clone(),
        deploys: vec![row::deploy_ref("host=build-1,unit=plangraph-keeper.service").unwrap()],
        note: Some("rollout done, schema 29".into()),
        by: "written by plangraph land-train finish".into(),
        project: None,
        keeper_router: vec!["keeper-router".into()],
        keeper_l1: vec!["keeper-l1".into()],
        data_workflow: "router-tests.yml".into(),
        data_deadline: Duration::from_secs(60),
        apply,
    }
}

/// A train checkout whose origin names `o/plangraph`, and a data clone of a bare `o/router-data`.
pub(super) fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let train = dir.path().join("train");
    let origin = dir.path().join("o/router-data.git");
    let seed = dir.path().join("seed");
    let data = dir.path().join("data");
    for path in [&train, &seed] {
        fs::create_dir_all(path).unwrap();
        sh_git(path, &["init", "-q", "-b", "main"]);
    }
    sh_git(
        &train,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/o/plangraph.git",
        ],
    );
    fs::create_dir_all(seed.join("router/docs")).unwrap();
    fs::write(seed.join(row::DECISIONS_LOG), LOG).unwrap();
    fs::write(seed.join(row::CHANGELOG), CHANGES).unwrap();
    for (key, value) in [("user.name", "t"), ("user.email", "t@example.test")] {
        sh_git(&seed, &["config", key, value]);
    }
    sh_git(&seed, &["add", "-A"]);
    sh_git(&seed, &["commit", "-qm", "seed"]);
    sh_git(
        dir.path(),
        &[
            "clone",
            "-q",
            "--bare",
            seed.to_str().unwrap(),
            origin.to_str().unwrap(),
        ],
    );
    sh_git(
        dir.path(),
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            data.to_str().unwrap(),
        ],
    );
    for (key, value) in [("user.name", "t"), ("user.email", "t@example.test")] {
        sh_git(&data, &["config", key, value]);
    }
    Fixture {
        _dir: dir,
        train,
        data,
        origin,
    }
}
