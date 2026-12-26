//! `plangraph setup` names OpenCode to the spawner when the daemon's PATH does not hold it.
#![cfg(target_os = "linux")]
use pg_worker_core::executable_test_support::write_executable_with_mode;
use plangraph_cli::setup::{run_selected, Mode, MANIFEST};
use std::{
    fs,
    path::{Path, PathBuf},
};

const ENV_FILE: &str = ".config/plangraph/plangraph.env";

/// Run only the OpenCode component and return its exit code.
fn run(home: &Path, mode: Mode) -> i32 {
    run_selected(home, MANIFEST, mode, Some("opencode-path")).0
}

/// Place a stand-in `opencode` program in a folder of the home.
fn program(home: &Path, folder: &str) -> PathBuf {
    let folder = home.join(folder);
    fs::create_dir_all(&folder).unwrap();
    let program = folder.join("opencode");
    write_executable_with_mode(&program, "#!/bin/sh\nexit 0\n", 0o755);
    program
}

/// What the environment file holds after the step on a home with `text` in it.
fn applied(home: &Path, text: &str) -> String {
    let file = home.join(ENV_FILE);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, text).unwrap();
    assert_eq!(run(home, Mode::Apply), 0);
    fs::read_to_string(file).unwrap()
}

/// (d) The installer's own folder is in no PATH of the daemon, so the computer's environment,
/// which the daemon's unit and the host profile share, names the program.
#[test]
fn opencode_outside_the_daemons_path_is_named_to_it() {
    let home = tempfile::tempdir().unwrap();
    let program = program(home.path(), ".opencode/bin");
    let file = home.path().join(ENV_FILE);
    assert_eq!(run(home.path(), Mode::Check), 1, "the missing line drifts");
    assert_eq!(run(home.path(), Mode::DryRun), 0);
    assert!(!file.exists(), "neither reading writes");
    assert_eq!(run(home.path(), Mode::Apply), 0);
    let line = format!("PLANGRAPH_OPENCODE_BIN={}\n", program.display());
    assert_eq!(fs::read_to_string(&file).unwrap(), line);
    assert_eq!(run(home.path(), Mode::Check), 0);
    // Other lines stay, also beside a generated host profile block.
    let block = "# BEGIN plangraph host profile\nA=1\n# END plangraph host profile\nPG_X=2\n";
    assert_eq!(applied(home.path(), block), format!("{block}{line}"));
}

/// A line the operator set, a program the daemon finds itself and no program change nothing.
#[test]
fn opencode_the_daemon_can_find_or_was_told_of_is_left_alone() {
    let home = tempfile::tempdir().unwrap();
    assert_eq!(applied(home.path(), "PG_X=2\n"), "PG_X=2\n");
    program(home.path(), ".opencode/bin");
    let told = "PLANGRAPH_OPENCODE_BIN=/srv/fixture/opencode\n";
    assert_eq!(applied(home.path(), told), told);
    // The computer's own PATH replaces the unit's.
    let own = format!("PATH={}\n", home.path().join(".opencode/bin").display());
    assert_eq!(applied(home.path(), &own), own);
    for searched in [".local/bin", ".cargo/bin", ".nvm/versions/node/v1/bin"] {
        let found = program(home.path(), searched);
        assert_eq!(applied(home.path(), "PG_X=2\n"), "PG_X=2\n", "{searched}");
        fs::remove_file(found).unwrap();
    }
}
