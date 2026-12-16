use super::{bash, fixture};

#[test]
fn a_directory_change_back_restores_the_previous_directory() {
    let f = fixture();
    assert!(bash(
        &f,
        "cd ~/.config/plangraph; cd ~/work; cd -; cat client.key"
    )
    .is_some());
    assert!(bash(&f, "cd ~/.config/plangraph; cd -; cat notes.txt").is_none());
}

#[test]
fn shell_brace_alternatives_are_checked_as_paths() {
    let f = fixture();
    for command in [
        "cat ~/.config/{other,plangraph}/{client.key,feeder.token}",
        "cat ~/{work/notes.txt,.config/plangraph/client.key}",
    ] {
        assert!(bash(&f, command).is_some(), "{command}");
    }
    assert!(bash(&f, "cat ~/work/{notes.txt,other.txt}").is_none());
}

#[test]
fn shell_brace_ranges_are_checked_as_paths() {
    let f = fixture();
    assert!(bash(&f, "cat ~/.config/plangrap{g..i}/client.key").is_some());
    assert!(bash(&f, "cat ~/work/notes{01..03}.txt").is_none());
}
